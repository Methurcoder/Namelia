#include <CoreFoundation/CoreFoundation.h>
#include <CoreGraphics/CoreGraphics.h>
#include <ImageIO/ImageIO.h>
#include <rapidocrlite/rapidocrlite.hpp>
#include <algorithm>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <stdexcept>

static rpocr::Image decode(const char *path) {
    auto *url = CFURLCreateFromFileSystemRepresentation(nullptr, reinterpret_cast<const UInt8 *>(path), std::char_traits<char>::length(path), false);
    if (!url) throw std::runtime_error("invalid image path");
    auto *source = CGImageSourceCreateWithURL(url, nullptr);
    CFRelease(url);
    if (!source) throw std::runtime_error("cannot open image");
    int max_pixels = 1800;
    auto *max_size = CFNumberCreate(nullptr, kCFNumberIntType, &max_pixels);
    const void *keys[] = {kCGImageSourceCreateThumbnailFromImageAlways,
        kCGImageSourceCreateThumbnailWithTransform, kCGImageSourceThumbnailMaxPixelSize};
    const void *values[] = {kCFBooleanTrue, kCFBooleanTrue, max_size};
    auto *options = CFDictionaryCreate(nullptr, keys, values, 3,
        &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
    auto *image = CGImageSourceCreateThumbnailAtIndex(source, 0, options);
    CFRelease(options);
    CFRelease(max_size);
    CFRelease(source);
    if (!image) throw std::runtime_error("cannot decode image");
    const auto width = CGImageGetWidth(image);
    const auto height = CGImageGetHeight(image);
    if (!width || !height || width > 1800 || height > 1800) {
        CGImageRelease(image);
        throw std::runtime_error("invalid OCR image dimensions");
    }
    std::vector<std::uint8_t> rgba(width * height * 4);
    auto *rgb = CGColorSpaceCreateDeviceRGB();
    auto *context = CGBitmapContextCreate(rgba.data(), width, height, 8, width * 4, rgb,
        static_cast<CGBitmapInfo>(kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big));
    CGColorSpaceRelease(rgb);
    if (!context) {
        CGImageRelease(image);
        throw std::runtime_error("cannot create raster image");
    }
    CGContextSetRGBFillColor(context, 1, 1, 1, 1);
    CGContextFillRect(context, CGRectMake(0, 0, width, height));
    CGContextDrawImage(context, CGRectMake(0, 0, width, height), image);
    CGContextRelease(context);
    CGImageRelease(image);
    rpocr::Image result{static_cast<int>(width), static_cast<int>(height), {}};
    result.rgb.resize(width * height * 3);
    for (size_t pixel = 0; pixel < width * height; ++pixel) {
        std::copy_n(rgba.data() + pixel * 4, 3, result.rgb.data() + pixel * 3);
    }
    return result;
}

int main(int argc, char **argv) {
    if (argc != 3) return 2;
    try {
        setenv("PPOCR_BENCH_THREADS", "4", 1);
        const auto contents = std::filesystem::canonical(argv[0]).parent_path().parent_path().parent_path();
        const auto data = contents / "Resources" / "ocr-models";
        auto image = decode(argv[1]);
        rpocr::Options options;
        options.backend = rpocr::Backend::cpu_only;
        options.det_threshold = 0.3F;
        options.det_box_threshold = 0.5F;
        options.det_unclip_ratio = 1.6F;
        options.det_mean.fill(0.5F);
        options.det_std.fill(0.5F);
        options.det_use_dilation = 1;
        options.use_cls = false;
        options.rec_batch_size = 6;
        options.rec_parallelism = 2;
        rpocr::OCR ocr((data / "PP-OCRv6_det_small.onnx").string(), (data / "PP-OCRv6_rec_small.onnx").string(),
            (data / "dictionary.txt").string(), options);
        std::ofstream output(argv[2]);
        if (!output) throw std::runtime_error("could not open OCR output");
        for (auto &line : ocr.Recognize(image)) {
            std::replace_if(line.text.begin(), line.text.end(), [](char c) { return c == '\t' || c == '\r' || c == '\n'; }, ' ');
            const auto &[x, y, w, h] = line.bbox;
            output << line.confidence << '\t' << static_cast<float>(h) / image.height
                << '\t' << static_cast<float>(y) / image.height
                << '\t' << (x + w / 2.0F) / image.width << '\t' << line.text << '\n';
        }
        return output ? 0 : 1;
    } catch (const std::exception &error) {
        std::cerr << error.what() << '\n';
        return 1;
    }
}
