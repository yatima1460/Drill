import SwiftUI

struct AnimatedIcon {
    struct Frame {
        let image: CGImage
        let milliseconds: UInt64
    }

    let id = UUID()
    let frames: [Frame]
    // A missing limit means the GIF repeats indefinitely.
    let repeatCount: Int?

    static func decodeGIF(_ path: Data) -> Self? {
        var output = Data(count: Int(DRILL_GIF_OUTPUT_BYTES))
        let length = output.withUnsafeMutableBytes { bytes in
            path.withUnsafeBytes { name in
                drill_decode_gif(name.bindMemory(to: UInt8.self).baseAddress, name.count,
                                 bytes.bindMemory(to: UInt8.self).baseAddress, bytes.count)
            }
        }
        guard length >= 8, length <= output.count else { return nil }
        func read32(at offset: Int) -> UInt32 {
            output.withUnsafeBytes { UInt32(littleEndian: $0.loadUnaligned(fromByteOffset: offset, as: UInt32.self)) }
        }
        let count = Int(read32(at: 0))
        let repetitions = read32(at: 4)
        let side = Int(DRILL_ICON_SIDE)
        let stride = 4 + Int(DRILL_ICON_RGBA_BYTES)
        guard (2...Int(DRILL_GIF_MAX_FRAMES)).contains(count), length == 8 + count * stride else { return nil }
        var frames: [Frame] = []
        for index in 0..<count {
            let start = 8 + index * stride
            let delay = read32(at: start)
            guard (100...10_000).contains(delay),
                  let provider = CGDataProvider(data: output.subdata(in: (start + 4)..<(start + stride)) as CFData),
                  let image = CGImage(width: side, height: side, bitsPerComponent: 8, bitsPerPixel: 32,
                                      bytesPerRow: side * 4, space: CGColorSpaceCreateDeviceRGB(),
                                      bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.last.rawValue),
                                      provider: provider, decode: nil, shouldInterpolate: true, intent: .defaultIntent)
            else { return nil }
            frames.append(Frame(image: image, milliseconds: UInt64(delay)))
        }
        return Self(frames: frames, repeatCount: repetitions == .max ? nil : Int(repetitions))
    }
}

struct AnimatedResultIcon: View {
    let animation: AnimatedIcon
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var frame = 0

    var body: some View {
        let displayed = !reduceMotion && animation.frames.indices.contains(frame) ? frame : 0
        Image(decorative: animation.frames[displayed].image, scale: 2)
            .resizable()
            .scaledToFit()
            .task(id: reduceMotion) {
                frame = 0
                guard !reduceMotion else { return }
                var remaining = animation.repeatCount
                while !Task.isCancelled {
                    do {
                        try await Task.sleep(nanoseconds: animation.frames[frame].milliseconds * 1_000_000)
                    } catch {
                        return
                    }
                    guard !Task.isCancelled else { return }
                    if frame + 1 < animation.frames.count {
                        frame += 1
                    } else {
                        if let loops = remaining {
                            guard loops > 0 else { return }
                            remaining = loops - 1
                        }
                        frame = 0
                    }
                }
            }
    }
}
