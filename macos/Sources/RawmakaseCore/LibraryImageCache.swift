import CRAWmakaseFFI
import CoreGraphics
import Foundation

/// Converts a Rust `RmImageBuffer` (`Arc<OwnedPixels>`) into a zero-copy
/// `CGImage` whose `CGDataProvider` releases the Rust allocation via the
/// `Send + Sync` `rm_buffer_release` callback on any CoreGraphics thread.
public func makeZeroCopyCGImage(from buffer: RmImageBuffer) -> CGImage? {
    guard
        let pixels = buffer.pixels,
        buffer.len > 0,
        buffer.width > 0,
        buffer.height > 0,
        buffer.bytes_per_row > 0
    else {
        if let owner = buffer.owner {
            rm_buffer_release(owner)
        }
        return nil
    }

    let releaseCallback: CGDataProviderReleaseDataCallback = { info, _, _ in
        rm_buffer_release(info)
    }
    guard let provider = CGDataProvider(
        dataInfo: buffer.owner,
        data: pixels,
        size: buffer.len,
        releaseData: releaseCallback
    ) else {
        rm_buffer_release(buffer.owner)
        return nil
    }

    let colorSpace = CGColorSpace(name: CGColorSpace.sRGB) ?? CGColorSpaceCreateDeviceRGB()
    let bitmapInfo = CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedLast.rawValue)
    return CGImage(
        width: Int(buffer.width),
        height: Int(buffer.height),
        bitsPerComponent: 8,
        bitsPerPixel: 32,
        bytesPerRow: Int(buffer.bytes_per_row),
        space: colorSpace,
        bitmapInfo: bitmapInfo,
        provider: provider,
        decode: nil,
        shouldInterpolate: true,
        intent: .defaultIntent
    )
}

/// Bounded generation-keyed `CGImage` cache for Library grid thumbnails.
@MainActor
public final class LibraryImageCache {
    private struct Entry {
        let generation: UInt64
        let image: CGImage
    }

    private var entries: [Int64: Entry] = [:]
    private var lruOrder: [Int64] = []
    private let capacity: Int

    public init(capacity: Int = 256) {
        self.capacity = max(16, capacity)
    }

    public func clear() {
        entries.removeAll()
        lruOrder.removeAll()
    }

    public func image(for photoId: Int64, fetch: (Int64) -> RmImageBuffer?) -> CGImage? {
        guard let buffer = fetch(photoId), buffer.pixels != nil else {
            return entries[photoId]?.image
        }
        if let existing = entries[photoId], existing.generation == buffer.generation {
            rm_buffer_release(buffer.owner)
            touch(photoId)
            return existing.image
        }
        guard let cg = makeZeroCopyCGImage(from: buffer) else {
            return entries[photoId]?.image
        }
        entries[photoId] = Entry(generation: buffer.generation, image: cg)
        touch(photoId)
        evictIfNeeded()
        return cg
    }

    private func touch(_ photoId: Int64) {
        if let idx = lruOrder.firstIndex(of: photoId) {
            lruOrder.remove(at: idx)
        }
        lruOrder.append(photoId)
    }

    private func evictIfNeeded() {
        while lruOrder.count > capacity {
            let evicted = lruOrder.removeFirst()
            entries.removeValue(forKey: evicted)
        }
    }
}
