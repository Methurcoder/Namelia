//! File-based updates from Namelia's official GitHub Releases.
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
#[cfg(unix)]
use std::time::{Duration, Instant};
use tempfile::{Builder, TempDir};
use zip::ZipArchive;

const REPO: &str = "https://github.com/Methurcoder/Namelia/releases";
const RELEASE_API: &str = "https://api.github.com/repos/Methurcoder/Namelia/releases/latest";
const MANIFEST_NAME: &str = "Namelia-update.json";
const MAX_METADATA: u64 = 2 * 1024 * 1024;
const MAX_ARCHIVE: u64 = 1024 * 1024 * 1024;
const HELPER_PREFIX: &str = "namelia-updater-";
const PARENT_STAMP: &str = "NAMELIA_UPDATE_PARENT_STAMP";
#[cfg(windows)]
const HELPER_NAME: &str = "namelia-update.exe";
#[cfg(not(windows))]
const HELPER_NAME: &str = "namelia-update";
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
#[cfg(windows)]
const WINDOWS_MARKER: &str = "Namelia-package-files.json";

#[derive(Clone, Copy)]
struct Platform {
    id: &'static str,
    root: &'static str,
    archive: &'static str,
    executable: &'static str,
    helper: &'static str,
    links: bool,
}

const MAC: Platform = Platform {
    id: "macos-arm64",
    root: "Namelia.app",
    archive: "Namelia-macOS-Preview.zip",
    executable: "Contents/MacOS/Namelia",
    helper: "Contents/MacOS/namelia-engine",
    links: true,
};
const WINDOWS: Platform = Platform {
    id: "windows-x64",
    root: "Namelia-Windows-x64",
    archive: "Namelia-Windows-x64.zip",
    executable: "Namelia.exe",
    helper: "namelia-cli.exe",
    links: false,
};

fn platform() -> Option<Platform> {
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some(MAC)
    } else if cfg!(all(windows, target_arch = "x86_64")) {
        Some(WINDOWS)
    } else {
        None
    }
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    size: u64,
    digest: Option<String>,
}

#[derive(Deserialize)]
struct Manifest {
    schema: u32,
    tag: String,
    packages: BTreeMap<String, Package>,
}

#[derive(Deserialize)]
struct Package {
    full: String,
    delta: Option<String>,
    files: BTreeMap<String, Entry>,
}

#[derive(Deserialize)]
struct Entry {
    sha256: String,
    bytes: u64,
    mode: u32,
    symlink: bool,
}

#[derive(Serialize)]
pub struct UpdateInfo {
    pub tag: String,
    pub release_url: String,
    pub can_install: bool,
}

fn version(value: &str) -> Option<[u32; 3]> {
    let mut parts = value.split('.');
    let mut result = [0; 3];
    for number in &mut result {
        let part = parts.next()?;
        *number = part.parse().ok()?;
        if number.to_string() != part {
            return None;
        }
    }
    parts.next().is_none().then_some(result)
}

fn newer(release: &Release) -> Result<bool> {
    let latest = release.tag_name.strip_prefix('v').and_then(version)
        .context("リリースのバージョンを確認できませんでした")?;
    let current = version(env!("CARGO_PKG_VERSION")).context("アプリのバージョンが不明です")?;
    Ok(!release.draft && !release.prerelease && latest > current)
}

fn curl() -> Result<Command> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let root = std::env::var_os("SystemRoot").context("Windowsのシステムフォルダが不明です")?;
        let mut command = Command::new(PathBuf::from(root).join("System32/curl.exe"));
        command.creation_flags(CREATE_NO_WINDOW);
        Ok(command)
    }
    #[cfg(not(windows))]
    Ok(Command::new("/usr/bin/curl"))
}

fn download(url: &str, destination: &Path, max_bytes: u64, timeout: u32) -> Result<()> {
    let output = curl()?
        .args(["-q", "--fail", "--silent", "--show-error", "--location", "--max-redirs", "4",
            "--proto", "=https", "--proto-redir", "=https", "--connect-timeout", "10",
            "--user-agent", concat!("Namelia/", env!("CARGO_PKG_VERSION"))])
        .arg("--max-time").arg(timeout.to_string())
        .arg("--max-filesize").arg(max_bytes.to_string())
        .arg("--output").arg(destination)
        .arg(url)
        .output().context("GitHubへの接続を開始できませんでした")?;
    ensure!(output.status.success(), "GitHubから取得できませんでした ({})",
        String::from_utf8_lossy(&output.stderr).trim());
    ensure!(fs::metadata(destination)?.len() <= max_bytes, "ダウンロードの容量が上限を超えています");
    Ok(())
}

fn release() -> Result<Release> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("release.json");
    download(RELEASE_API, &path, MAX_METADATA, 30)?;
    Ok(serde_json::from_reader(File::open(path)?)?)
}

fn valid_hash(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn hash(reader: &mut impl Read) -> Result<String> {
    let mut digest = Sha256::new();
    io::copy(reader, &mut digest)?;
    Ok(format!("{:x}", digest.finalize()))
}

impl Release {
    fn asset(&self, name: &str, max_bytes: u64) -> Option<&Asset> {
        self.assets.iter().find(|asset| {
            asset.name == name && (1..=max_bytes).contains(&asset.size)
                && asset.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")).is_some_and(valid_hash)
        })
    }

    fn fetch(&self, name: &str, destination: &Path, max_bytes: u64) -> Result<()> {
        let asset = self.asset(name, max_bytes).context("検証できる更新ファイルがありません")?;
        download(&format!("{REPO}/download/{}/{name}", self.tag_name), destination, asset.size, 300)?;
        let mut file = File::open(destination)?;
        ensure!(file.metadata()?.len() == asset.size
                && asset.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")) == Some(&hash(&mut file)?),
            "ダウンロードしたファイルを検証できませんでした");
        Ok(())
    }
}

pub fn check() -> Result<Option<UpdateInfo>> {
    let release = release()?;
    if !newer(&release)? {
        return Ok(None);
    }
    let can_install = platform().is_some_and(|p| release.asset(p.archive, MAX_ARCHIVE).is_some())
        && release.asset(MANIFEST_NAME, MAX_METADATA).is_some();
    Ok(Some(UpdateInfo {
        release_url: format!("{REPO}/tag/{}", release.tag_name),
        tag: release.tag_name,
        can_install,
    }))
}

fn safe_path(path: &str) -> bool {
    !path.is_empty() && path.split('/').all(|part| {
        !part.is_empty() && part != "." && part != ".."
            && !part.starts_with(' ') && !part.ends_with([' ', '.'])
            && !part.bytes().any(|b| b.is_ascii_control() || b"\\:*?\"<>|".contains(&b))
            && !matches!(part.split('.').next().unwrap_or("").to_ascii_uppercase().as_str(), "CON" | "PRN" | "AUX" | "NUL")
            && !(part.len() >= 4 && (part.get(..3).is_some_and(|p| p.eq_ignore_ascii_case("COM") || p.eq_ignore_ascii_case("LPT")))
                && matches!(part.as_bytes()[3], b'1'..=b'9') && (part.len() == 4 || part.as_bytes()[4] == b'.'))
    })
}

impl Package {
    fn validate(&self, p: Platform) -> Result<()> {
        ensure!(self.full == p.archive, "更新対象のプラットフォームが一致しません");
        ensure!(self.delta.as_ref().is_none_or(|name| *name == format!("Namelia-delta-{}.zip", p.id)),
            "差分ファイル名が不正です");
        ensure!(self.files.get(p.executable).is_some_and(|entry| !entry.symlink)
                && self.files.get(p.helper).is_some_and(|entry| !entry.symlink),
            "更新に必要な実行ファイルがありません");
        let mut paths = HashSet::new();
        let mut total = 0;
        for (path, entry) in &self.files {
            ensure!(safe_path(path) && paths.insert(path.to_lowercase()) && valid_hash(&entry.sha256)
                    && entry.bytes <= MAX_ARCHIVE && matches!(entry.mode, 0o644 | 0o755)
                    && (!entry.symlink || (p.links && (1..=255).contains(&entry.bytes))),
                "更新ファイルの一覧が不正です");
            total += entry.bytes;
            ensure!(total <= 2 * MAX_ARCHIVE, "更新の展開サイズが上限を超えています");
        }
        for path in &paths {
            for (parent, _) in path.match_indices('/') {
                ensure!(!paths.contains(&path[..parent]), "更新ファイルのパスが重複しています");
            }
        }
        Ok(())
    }
}

fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const REPARSE_POINT: u32 = 0x400;
        meta.file_attributes() & REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    meta.file_type().is_symlink()
}

fn walk(root: &Path, dir: &str, visit: &mut impl FnMut(&str, &fs::Metadata) -> Result<()>) -> Result<()> {
    for item in fs::read_dir(root.join(dir))? {
        let item = item?;
        let name = item.file_name();
        let name = name.to_str().context("ファイル名を読み込めませんでした")?;
        let path = if dir.is_empty() { name.to_owned() } else { format!("{dir}/{name}") };
        let meta = fs::symlink_metadata(item.path())?;
        visit(&path, &meta)?;
        if !is_link(&meta) && meta.is_dir() {
            walk(root, &path, visit)?;
        }
    }
    Ok(())
}

fn link_bytes(path: &Path) -> Result<Vec<u8>> {
    Ok(fs::read_link(path)?.to_str().context("シンボリックリンクの名前が不正です")?.as_bytes().to_vec())
}

fn local_files(root: &Path, package: &Package) -> Result<HashMap<(String, bool), PathBuf>> {
    let mut available = HashMap::new();
    let sizes: HashSet<_> = package.files.values().map(|entry| (entry.bytes, entry.symlink)).collect();
    walk(root, "", &mut |path, meta| {
        let source = root.join(path);
        let link = is_link(meta);
        let digest = if link {
            let value = link_bytes(&source)?;
            if !sizes.contains(&(value.len() as u64, true)) { return Ok(()); }
            hash(&mut value.as_slice())?
        } else if meta.is_file() && sizes.contains(&(meta.len(), false)) {
            hash(&mut File::open(&source)?)?
        } else {
            return Ok(());
        };
        available.insert((digest, link), source);
        Ok(())
    })?;
    Ok(available)
}

fn write_entry(path: &Path, entry: &Entry, mut data: impl Read) -> Result<()> {
    fs::create_dir_all(path.parent().context("更新ファイルに保存先がありません")?)?;
    if entry.symlink {
        let mut value = Vec::new();
        data.take(entry.bytes + 1).read_to_end(&mut value)?;
        ensure!(value.len() as u64 == entry.bytes && hash(&mut value.as_slice())? == entry.sha256,
            "シンボリックリンクを検証できませんでした");
        let target = std::str::from_utf8(&value)?;
        ensure!(safe_path(target) && !target.contains('/'), "更新のシンボリックリンク先が不正です");
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, path)?;
        #[cfg(not(unix))]
        anyhow::bail!("このOSでは配布ファイルのシンボリックリンクに対応していません");
    } else {
        let mut file = File::options().read(true).write(true).create_new(true).open(path)?;
        let written = io::copy(&mut (&mut data).take(entry.bytes + 1), &mut file)?;
        use std::io::Seek;
        file.rewind()?;
        ensure!(written == entry.bytes && hash(&mut file)? == entry.sha256,
            "更新ファイルを検証できませんでした: {}", path.display());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(entry.mode))?;
        }
    }
    Ok(())
}

fn assemble(p: Platform, package: &Package, stage: &Path, archive: Option<&Path>,
            local: &HashMap<(String, bool), PathBuf>) -> Result<()> {
    let mut zip = archive.map(|path| ZipArchive::new(File::open(path)?)).transpose()?;
    for (path, entry) in &package.files {
        let destination = stage.join(path);
        if let Some(source) = local.get(&(entry.sha256.clone(), entry.symlink)) {
            if entry.symlink {
                write_entry(&destination, entry, link_bytes(source)?.as_slice())?;
            } else {
                // Rehash while assembling in case the installed file changed during the scan.
                write_entry(&destination, entry, File::open(source)?)?;
            }
        } else {
            let mut data = zip.as_mut().context("この版に適用できる差分がありません")?
                .by_name(&format!("{}/{path}", p.root))?;
            ensure!(!data.is_dir() && data.size() == entry.bytes, "ZIPの更新ファイルが不正です");
            write_entry(&destination, entry, &mut data)?;
        }
    }
    Ok(())
}

fn stage_payload(
    p: Platform, package: &Package, root: &Path, work: &Path,
    delta: Option<&str>, fetch: impl Fn(&str, &Path) -> Result<()>,
) -> Result<()> {
    let stage = work.join(p.root);
    let archive = work.join("payload.zip");
    let differential = || -> Result<()> {
        let local = local_files(root, package)?;
        let missing = package.files.values().any(|entry| !local.contains_key(&(entry.sha256.clone(), entry.symlink)));
        if missing {
            fetch(delta.context("差分が提供されていません")?, &archive)?;
        }
        assemble(p, package, &stage, missing.then_some(archive.as_path()), &local)
    };
    if differential().and_then(|()| verify_payload(p, &stage)).is_err() {
        if stage.exists() {
            fs::remove_dir_all(&stage)?;
        }
        fetch(&package.full, &archive)?;
        assemble(p, package, &stage, Some(&archive), &HashMap::new())?;
        verify_payload(p, &stage)?;
    }
    if archive.exists() {
        fs::remove_file(archive)?;
    }
    Ok(())
}

fn verify_payload(p: Platform, stage: &Path) -> Result<()> {
    if p.links {
        let output = Command::new("/usr/bin/codesign")
            .args(["--verify", "--deep", "--strict", "-R=identifier \"dev.namelia.Namelia\""])
            .arg(stage).output()?;
        ensure!(output.status.success(), "macOSアプリの署名を検証できませんでした: {}",
            String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(())
}

fn managed_install(p: Platform, root: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(root)?;
    ensure!(meta.is_dir() && !is_link(&meta) && root.join(p.executable).is_file() && root.join(p.helper).is_file(),
        "この場所ではアプリ内から更新できません。リリースページを開いてください。");
    #[cfg(target_os = "macos")]
    {
        ensure!(root.extension().is_some_and(|ext| ext == "app")
            && !root.components().any(|c| c.as_os_str() == "AppTranslocation"),
            "アプリを「アプリケーション」に移動してから更新してください");
        let info = Command::new("/usr/bin/codesign").args(["-dv"]).arg(root).output()?;
        ensure!(info.status.success() && String::from_utf8_lossy(&info.stderr).lines().any(|line| line == "Signature=adhoc"),
            "この配布形式の更新はリリースページから行ってください");
    }
    #[cfg(windows)]
    {
        let winget = root.components().any(|part| {
            part.as_os_str().to_str().is_some_and(|name| {
                name.eq_ignore_ascii_case("WinGet") || name.eq_ignore_ascii_case("Microsoft.WinGet.Packages")
            })
        });
        ensure!(root.file_name().is_some_and(|n| n == p.root) && !winget,
            "このインストールはリリースページまたは元の配布元から更新してください");
        let marker = root.join(WINDOWS_MARKER);
        let meta = fs::symlink_metadata(&marker).context("このインストールはリリースページから更新してください")?;
        ensure!(!is_link(&meta) && meta.is_file() && meta.len() < MAX_METADATA, "配布ファイル一覧が不正です");
        let files: HashSet<String> = serde_json::from_reader(File::open(marker)?)?;
        let dirs: HashSet<_> = files.iter().flat_map(|f| f.match_indices('/').map(|(i, _)| &f[..i])).collect();
        walk(root, "", &mut |path, meta| {
            ensure!(!is_link(meta) && (if meta.is_dir() { dirs.contains(path) } else { files.contains(path) }),
                "Nameliaの配布ファイル以外を含むフォルダは自動で置き換えられません");
            Ok(())
        })?;
    }
    Ok(())
}

fn work_dir(root: &Path) -> Result<TempDir> {
    Builder::new().prefix(".namelia-update-").tempdir_in(root.parent().context("更新の保存先が不明です")?)
        .context("インストール先に書き込めません。リリースページから更新してください。")
}

/// Download and verify before starting the helper. The UI quits only once this succeeds.
pub fn prepare(tag: &str, root: &Path, parent_pid: u32) -> Result<()> {
    let p = platform().context("このOSではアプリ内更新を利用できません")?;
    managed_install(p, root)?;
    let parent_stamp = process_stamp(parent_pid)?.context("更新対象のNameliaが起動していません")?;
    let release = release()?;
    ensure!(newer(&release)? && release.tag_name == tag, "公開されているバージョンが変わりました。更新を確認し直してください。");
    let work = work_dir(root)?;
    let manifest_path = work.path().join(MANIFEST_NAME);
    release.fetch(MANIFEST_NAME, &manifest_path, MAX_METADATA)?;
    let manifest: Manifest = serde_json::from_reader(File::open(manifest_path)?)?;
    ensure!(manifest.schema == 1 && manifest.tag == release.tag_name, "更新のバージョン情報が一致しません");
    let package = manifest.packages.get(p.id).context("このOS用の配布ファイルがありません")?;
    package.validate(p)?;
    let full = release.asset(&package.full, MAX_ARCHIVE).context("完全版を検証できません")?;
    let delta = package.delta.as_deref().filter(|name| {
        release.asset(name, MAX_ARCHIVE).is_some_and(|asset| asset.size < full.size)
    });
    stage_payload(p, package, root, work.path(), delta, |name, path| {
        release.fetch(name, path, MAX_ARCHIVE)
    })?;

    // Windows locks running executables and their parent directory. Put the helper outside
    // both the installed package and the directory that is renamed into its place.
    let helper_dir = Builder::new().prefix(HELPER_PREFIX).tempdir()?;
    let helper = helper_dir.path().join(HELPER_NAME);
    fs::copy(root.join(p.helper), &helper)?;
    let log = crate::config::log_path("update.log");
    let output = File::options().create(true).append(true).open(log)?;
    let mut process = Command::new(&helper);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        process.creation_flags(CREATE_NO_WINDOW);
    }
    process.env(PARENT_STAMP, parent_stamp.to_string()).arg("update-apply")
        .arg(parent_pid.to_string()).arg(root).arg(work.path()).arg(helper_dir.path())
        .current_dir(work.path().parent().context("更新の作業フォルダが不明です")?)
        .stdin(Stdio::null()).stdout(output.try_clone()?).stderr(output)
        .spawn().context("更新を適用するプロセスを起動できませんでした")?;
    let _ = work.keep();
    let _ = helper_dir.keep();
    Ok(())
}

#[cfg(target_os = "macos")]
fn process_stamp(pid: u32) -> Result<Option<u64>> {
    let pid = i32::try_from(pid)?;
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
    let read = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, info.as_mut_ptr().cast(), size) };
    if read != size {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::ESRCH) {
            return Ok(None);
        }
        return Err(error.into());
    }
    let info = unsafe { info.assume_init() };
    Ok((info.pbi_status != libc::SZOMB)
        .then_some(info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec))
}

#[cfg(windows)]
fn windows_process_stamp(handle: windows::Win32::Foundation::HANDLE) -> Result<u64> {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::GetProcessTimes;
    let (mut creation, mut exit, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user)?; }
    Ok((u64::from(creation.dwHighDateTime) << 32) | u64::from(creation.dwLowDateTime))
}

#[cfg(windows)]
fn with_windows_process<T>(
    pid: u32,
    operation: impl FnOnce(windows::Win32::Foundation::HANDLE) -> Result<T>,
) -> Result<Option<T>> {
    use windows::Win32::Foundation::{CloseHandle, ERROR_INVALID_PARAMETER};
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE};
    let handle = match unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, false, pid) } {
        Ok(handle) => handle,
        Err(error) if error.code() == windows::core::HRESULT::from_win32(ERROR_INVALID_PARAMETER.0) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let result = operation(handle);
    let close = unsafe { CloseHandle(handle) };
    let value = result?;
    close?;
    Ok(Some(value))
}

#[cfg(windows)]
fn process_stamp(pid: u32) -> Result<Option<u64>> {
    with_windows_process(pid, windows_process_stamp)
}

#[cfg(not(any(target_os = "macos", windows)))]
fn process_stamp(_pid: u32) -> Result<Option<u64>> {
    Ok(None)
}

fn wait_for_exit(pid: u32, stamp: u64) -> Result<()> {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::WAIT_OBJECT_0;
        use windows::Win32::System::Threading::WaitForSingleObject;
        with_windows_process(pid, |handle| {
            if windows_process_stamp(handle)? == stamp {
                let waited = unsafe { WaitForSingleObject(handle, 60_000) };
                ensure!(waited == WAIT_OBJECT_0, "Nameliaの終了を待ちきれませんでした");
            }
            Ok(())
        })?;
    }
    #[cfg(unix)]
    {
        let deadline = Instant::now() + Duration::from_secs(60);
        while process_stamp(pid)? == Some(stamp) {
            ensure!(Instant::now() < deadline, "Nameliaの終了を待ちきれませんでした");
            std::thread::sleep(Duration::from_millis(150));
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn swap(left: &Path, right: &Path) -> Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let left = CString::new(left.as_os_str().as_bytes())?;
    let right = CString::new(right.as_os_str().as_bytes())?;
    let status = unsafe { libc::renamex_np(left.as_ptr(), right.as_ptr(), libc::RENAME_SWAP) };
    if status != 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}

fn restart(p: Platform, root: &Path) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        let _ = p;
        ensure!(Command::new("/usr/bin/open").arg(root).status()?.success(), "更新後にNameliaを開けませんでした");
    }
    #[cfg(not(target_os = "macos"))]
    {
        Command::new(root.join(p.executable)).current_dir(root).spawn()?;
    }
    Ok(())
}

fn replace(p: Platform, root: &Path, work: &Path) -> Result<()> {
    let stage = work.join(p.root);
    verify_payload(p, &stage)?;
    #[cfg(target_os = "macos")]
    {
        swap(root, &stage)?;
        if let Err(error) = restart(p, root) {
            swap(root, &stage).with_context(|| format!("旧版の復元に失敗しました。保存先: {}", stage.display()))?;
            return Err(error);
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let backup = work.join("previous");
        fs::rename(root, &backup)?;
        let restore = |error| -> Result<()> {
            fs::rename(&backup, root).with_context(|| format!("旧版の復元に失敗しました。保存先: {}", backup.display()))?;
            Err(error)
        };
        if let Err(error) = fs::rename(&stage, root) {
            return restore(error.into());
        }
        if let Err(error) = restart(p, root) {
            fs::rename(root, &stage).with_context(|| {
                format!("旧版を復元できませんでした。保存先: {}", backup.display())
            })?;
            return restore(error);
        }
    }
    Ok(())
}

pub fn apply(pid: u32, root: &Path, work: &Path, helper_dir: &Path) -> Result<()> {
    let p = platform().context("このOSではアプリ内更新を利用できません")?;
    let current_exe = std::env::current_exe()?;
    let helper_meta = fs::symlink_metadata(helper_dir)?;
    let helper_dir = helper_dir.canonicalize()?;
    let work_meta = fs::symlink_metadata(work)?;
    ensure!(pid != 0 && pid != std::process::id()
        && current_exe.canonicalize()? == helper_dir.join(HELPER_NAME)
        && helper_meta.is_dir() && !is_link(&helper_meta)
        && helper_dir.parent() == Some(std::env::temp_dir().canonicalize()?.as_path())
        && helper_dir.file_name().and_then(|s| s.to_str()).is_some_and(|s| s.starts_with(HELPER_PREFIX))
        && work.parent() == root.parent()
        && work.file_name().and_then(|s| s.to_str()).is_some_and(|s| s.starts_with(".namelia-update-"))
        && work_meta.is_dir() && !is_link(&work_meta), "更新の作業フォルダが不正です");
    let waited = std::env::var(PARENT_STAMP).ok().and_then(|value| value.parse::<u64>().ok())
        .context("更新対象のプロセスを確認できません")
        .and_then(|stamp| wait_for_exit(pid, stamp));
    if let Err(error) = waited {
        crate::platform::notify("Nameliaを更新できませんでした", &format!("{error:#}"));
        let _ = fs::remove_dir_all(work);
        cleanup_helper(&helper_dir);
        return Err(error);
    }
    if let Err(error) = managed_install(p, root).and_then(|()| replace(p, root, work)) {
        crate::platform::notify("Nameliaを更新できませんでした", &format!("{error:#}"));
        if root.join(p.executable).is_file() {
            let _ = restart(p, root);
        }
        return Err(error);
    }
    let _ = fs::remove_dir_all(work);
    cleanup_helper(&helper_dir);
    Ok(())
}

fn cleanup_helper(dir: &Path) {
    #[cfg(unix)]
    let _ = fs::remove_dir_all(dir);
    #[cfg(windows)]
    // The loaded image cannot be deleted until this updater has exited.
    let _ = windows_cleanup(dir);
}

#[cfg(windows)]
fn windows_cleanup(dir: &Path) -> Result<()> {
    use std::os::windows::process::CommandExt;
    let system = PathBuf::from(std::env::var_os("SystemRoot").context("Windowsのシステムフォルダが不明です")?);
    Command::new(system.join("System32/WindowsPowerShell/v1.0/powershell.exe"))
        .creation_flags(CREATE_NO_WINDOW)
        .args(["-NoProfile", "-NonInteractive", "-Command",
            "Wait-Process -Id ([int]$env:NAMELIA_UPDATER_PID) -ErrorAction SilentlyContinue; [IO.File]::Delete($env:NAMELIA_UPDATER_EXE); [IO.Directory]::Delete($env:NAMELIA_UPDATER_TEMP)"])
        .env("NAMELIA_UPDATER_PID", std::process::id().to_string())
        .env("NAMELIA_UPDATER_TEMP", dir)
        .env("NAMELIA_UPDATER_EXE", dir.join(HELPER_NAME))
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .spawn()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::io::Write;

    #[cfg(target_os = "macos")]
    #[test]
    fn update_wait_handles_a_reaped_child_and_a_different_process_identity() -> Result<()> {
        let mut child = Command::new("/bin/sleep").arg("0.25").spawn()?;
        let pid = child.id();
        let stamp = process_stamp(pid)?.context("child did not start")?;
        wait_for_exit(pid, stamp.wrapping_add(1))?;
        assert!(child.try_wait()?.is_none());
        wait_for_exit(pid, stamp)?;
        assert!(child.wait()?.success());
        wait_for_exit(pid, stamp)
    }

    fn archive(path: &Path, files: &[(&str, &[u8])]) -> Result<()> {
        let mut zip = zip::ZipWriter::new(File::create(path)?);
        for (file, bytes) in files {
            zip.start_file(format!("{}/{file}", WINDOWS.root), zip::write::SimpleFileOptions::default())?;
            zip.write_all(bytes)?;
        }
        zip.finish()?;
        Ok(())
    }

    #[test]
    fn differential_reuses_matching_files_and_full_recovers_from_missing_content() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let installed = temp.path().join(WINDOWS.root);
        fs::create_dir(&installed)?;
        fs::write(installed.join(WINDOWS.executable), b"old executable")?;
        fs::write(installed.join(WINDOWS.helper), b"helper")?;
        fs::write(installed.join("old-library.dll"), b"library")?;

        let files: [(&str, &[u8]); 3] = [
            (WINDOWS.executable, b"new executable"),
            (WINDOWS.helper, b"helper"),
            ("new-library.dll", b"library"),
        ];
        let package = Package {
            full: WINDOWS.archive.into(),
            delta: Some("Namelia-delta-windows-x64.zip".into()),
            files: files.iter().map(|&(path, mut bytes)| {
                let length = bytes.len() as u64;
                Ok((path.to_owned(), Entry {
                    sha256: hash(&mut bytes)?,
                    bytes: length,
                    mode: 0o755,
                    symlink: false,
                }))
            }).collect::<Result<_>>()?,
        };
        package.validate(WINDOWS)?;
        let delta = package.delta.as_deref().unwrap();
        archive(&temp.path().join(delta), &files[..1])?;
        archive(&temp.path().join(&package.full), &files)?;

        let downloads = RefCell::new(Vec::new());
        let fetch = |name: &str, path: &Path| {
            downloads.borrow_mut().push(name.to_owned());
            fs::copy(temp.path().join(name), path)?;
            Ok(())
        };
        let differential = tempfile::tempdir_in(temp.path())?;
        stage_payload(WINDOWS, &package, &installed, differential.path(), Some(delta), fetch)?;
        assert_eq!(*downloads.borrow(), [delta]);
        let target = differential.path().join(WINDOWS.root);
        assert_eq!(fs::read(target.join("new-library.dll"))?, b"library");
        assert!(!target.join("old-library.dll").exists());

        fs::write(installed.join("old-library.dll"), b"broken!")?;
        downloads.borrow_mut().clear();
        let full = tempfile::tempdir_in(temp.path())?;
        stage_payload(WINDOWS, &package, &installed, full.path(), Some(delta), fetch)?;
        assert_eq!(*downloads.borrow(), [delta, &package.full]);
        assert_eq!(fs::read(full.path().join(WINDOWS.root).join("new-library.dll"))?, b"library");

        archive(&temp.path().join(&package.full), &[(WINDOWS.executable, b"bad executable"), files[1], files[2]])?;
        let broken = tempfile::tempdir_in(temp.path())?;
        assert!(stage_payload(WINDOWS, &package, &installed, broken.path(), Some(delta), fetch).is_err());
        assert_eq!(fs::read(installed.join(WINDOWS.executable))?, b"old executable");
        Ok(())
    }

    #[test]
    fn inventory_rejects_paths_that_can_escape_or_alias_a_package() {
        for path in ["../escape", "/absolute", "C:/drive", "llama\\..\\escape", "NUL.dll",
            "llama/COM1.txt", "llama/space ", "llama/parent/../escape"] {
            assert!(!safe_path(path), "{path}");
        }
        assert!(safe_path("Contents/MacOS/llama/libggml.1.dylib"));
        assert!(version("1.10.0") > version("1.9.9"));
        assert!(version("01.2.3").is_none());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_bundle_swap_leaves_the_previous_bundle_available_for_rollback() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let old = temp.path().join("Namelia.app");
        let work = work_dir(&old)?;
        let staged = work.path().join("Namelia.app");
        fs::create_dir(&old)?;
        fs::create_dir(&staged)?;
        fs::write(old.join("version"), b"old")?;
        fs::write(staged.join("version"), b"new")?;
        swap(&old, &staged)?;
        assert_eq!(fs::read(old.join("version"))?, b"new");
        assert_eq!(fs::read(staged.join("version"))?, b"old");
        swap(&old, &staged)?;
        assert_eq!(fs::read(old.join("version"))?, b"old");
        Ok(())
    }
}
