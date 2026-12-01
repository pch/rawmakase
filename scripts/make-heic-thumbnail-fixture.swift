// A synthetic HEIC with its own thumbnail (`thmb`), written by macOS's ImageIO
// as an iPhone's photos are: tests/data/formats/thumbnailed.heic.
//
// Usage: swift scripts/make-heic-thumbnail-fixture.swift tests/data/formats
// Every image is drawn here; nothing comes from a camera or a photo.
//
// 1024x768 8-bit Display P3 in four flat quadrants, red, green, blue and near
// white clockwise from the top left as stored, so a thumbnail turned, mirrored
// or converted from the wrong colors is caught; EXIF orientation 6, written as
// `irot` on the image and its thumbnail, and ImageIO's own thumbnail of it.
import CoreGraphics
import Foundation
import ImageIO

let out = URL(fileURLWithPath: CommandLine.arguments[1])
let (w, h) = (1024, 768)
let p3 = CGColorSpace(name: CGColorSpace.displayP3)!
let colors: [[UInt8]] = [[220, 40, 30], [30, 200, 60], [230, 230, 220], [40, 60, 210]]
var px = [UInt8](repeating: 255, count: w * h * 4)
for y in 0..<h {
    for x in 0..<w {
        let quadrant = y < h / 2 ? (x < w / 2 ? 0 : 1) : (x < w / 2 ? 3 : 2)
        for c in 0..<3 { px[(y * w + x) * 4 + c] = colors[quadrant][c] }
    }
}
let provider = CGDataProvider(data: Data(px) as CFData)!
let image = CGImage(
    width: w, height: h, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: w * 4, space: p3,
    bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipLast.rawValue),
    provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent)!
let dest = CGImageDestinationCreateWithURL(
    out.appendingPathComponent("thumbnailed.heic") as CFURL, "public.heic" as CFString, 1, nil)!
let props: [CFString: Any] = [
    kCGImageDestinationLossyCompressionQuality: 0.5,
    kCGImagePropertyOrientation: 6,
    kCGImageDestinationEmbedThumbnail: true,
]
CGImageDestinationAddImage(dest, image, props as CFDictionary)
precondition(CGImageDestinationFinalize(dest))
