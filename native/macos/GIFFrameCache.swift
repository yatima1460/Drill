import CoreGraphics
import Darwin
import Foundation
import os

struct ResidentFileVersion: Hashable, Sendable {
    let device: dev_t
    let inode: ino_t
    let size: off_t
    let modificationSeconds: Int
    let modificationNanos: Int
    let changeSeconds: Int
    let changeNanos: Int

    init(_ info: stat) {
        device = info.st_dev
        inode = info.st_ino
        size = info.st_size
        modificationSeconds = info.st_mtimespec.tv_sec
        modificationNanos = info.st_mtimespec.tv_nsec
        changeSeconds = info.st_ctimespec.tv_sec
        changeNanos = info.st_ctimespec.tv_nsec
    }
}

// Only decoded frames are cached. A result row owns its own playback task.
final class GIFFrameCache: Sendable {
    struct Key: Hashable {
        let path: Data
        let version: ResidentFileVersion
    }

    private struct Entry {
        let animation: AnimatedIcon
        let cost: Int
    }

    private struct Contents {
        var entries: [Key: Entry] = [:]
        var oldestFirst: [Key] = []
        var bytes = 0
    }

    private let contents = OSAllocatedUnfairLock(initialState: Contents())
    private let byteLimit: Int
    private let entryLimit: Int

    init(byteLimit: Int = 24 * 1024 * 1024, entryLimit: Int = 128) {
        self.byteLimit = byteLimit
        self.entryLimit = entryLimit
    }

    func animation(for key: Key) -> AnimatedIcon? {
        contents.withLock { cache in
            guard let entry = cache.entries[key] else { return nil }
            cache.oldestFirst.removeAll { $0 == key }
            cache.oldestFirst.append(key)
            return entry.animation
        }
    }

    func insert(_ animation: AnimatedIcon, for key: Key) {
        let cost = animation.frames.reduce(0) { $0 + $1.image.bytesPerRow * $1.image.height + 256 }
        guard cost <= byteLimit, entryLimit > 0 else { return }
        contents.withLock { cache in
            if let previous = cache.entries.removeValue(forKey: key) {
                cache.bytes -= previous.cost
                cache.oldestFirst.removeAll { $0 == key }
            }
            while cache.entries.count >= entryLimit || cache.bytes + cost > byteLimit {
                let oldest = cache.oldestFirst.removeFirst()
                if let removed = cache.entries.removeValue(forKey: oldest) { cache.bytes -= removed.cost }
            }
            cache.entries[key] = Entry(animation: animation, cost: cost)
            cache.oldestFirst.append(key)
            cache.bytes += cost
        }
    }
}
