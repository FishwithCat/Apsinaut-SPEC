// swiftc -O scripts/encode.swift -o runs/encode
// target/release/apsinaut --frames flight | runs/encode flight.mp4 3600
import Accelerate
import AVFoundation
import Foundation

let paired = CommandLine.arguments.last == "--paired"
let width = paired ? 3200 : 1600
let height = 1000
let row = width * 4
let frameSize = row * height
let fps: Int32 = 30

enum Failure: Error {
    case invalidArguments, incompleteFrame(Int), allocation, encoding, validation
}

func encode(_ url: URL, expected: Int) throws {
    let writer = try AVAssetWriter(outputURL: url, fileType: .mp4)
    let input = AVAssetWriterInput(mediaType: .video, outputSettings: [
        AVVideoCodecKey: AVVideoCodecType.h264,
        AVVideoWidthKey: width, AVVideoHeightKey: height,
        AVVideoCompressionPropertiesKey: [
            AVVideoAverageBitRateKey: paired ? 48_000_000 : 16_000_000,
            AVVideoExpectedSourceFrameRateKey: fps,
            AVVideoAllowFrameReorderingKey: false,
            AVVideoMaxKeyFrameIntervalKey: 60,
            AVVideoProfileLevelKey: AVVideoProfileLevelH264HighAutoLevel
        ] as [String: Any]
    ])
    let adaptor = AVAssetWriterInputPixelBufferAdaptor(assetWriterInput: input,
        sourcePixelBufferAttributes: [
            kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA,
            kCVPixelBufferWidthKey as String: width,
            kCVPixelBufferHeightKey as String: height
        ])
    writer.add(input)
    guard writer.startWriting() else { throw writer.error ?? Failure.encoding }
    writer.startSession(atSourceTime: .zero)
    guard let pool = adaptor.pixelBufferPool else { throw Failure.allocation }
    let raw = UnsafeMutableRawPointer.allocate(byteCount: frameSize, alignment: 64)
    defer { raw.deallocate() }
    var source = vImage_Buffer(data: raw, height: UInt(height), width: UInt(width), rowBytes: row)
    for index in 0..<expected {
        try autoreleasepool {
            var received = 0
            while received < frameSize {
                let n = read(STDIN_FILENO, raw.advanced(by: received), frameSize - received)
                if n < 0 && errno == EINTR { continue }
                guard n > 0 else { throw Failure.incompleteFrame(index) }
                received += n
            }
            while !input.isReadyForMoreMediaData {
                guard writer.status == .writing else { throw writer.error ?? Failure.encoding }
                usleep(2000)
            }
            var buffer: CVPixelBuffer?
            guard CVPixelBufferPoolCreatePixelBuffer(nil, pool, &buffer) == kCVReturnSuccess,
                let pixel = buffer else { throw Failure.allocation }
            CVPixelBufferLockBaseAddress(pixel, [])
            var dst = vImage_Buffer(data: CVPixelBufferGetBaseAddress(pixel),
                height: UInt(height), width: UInt(width), rowBytes: CVPixelBufferGetBytesPerRow(pixel))
            let result = vImagePermuteChannels_ARGB8888(&source, &dst, [2,1,0,3], 0)
            CVPixelBufferUnlockBaseAddress(pixel, [])
            let time = CMTime(value: Int64(index), timescale: fps)
            guard result == 0, adaptor.append(pixel, withPresentationTime: time)
                else { throw writer.error ?? Failure.encoding }
        }
    }
    guard read(STDIN_FILENO, raw, 1) == 0 else { throw Failure.validation }
    input.markAsFinished()
    writer.endSession(atSourceTime: CMTime(value: Int64(expected), timescale: fps))
    let done = DispatchSemaphore(value: 0)
    writer.finishWriting { done.signal() }
    done.wait()
    guard writer.status == .completed else { throw writer.error ?? Failure.encoding }
}

// Check the final container, including timestamps and sample count.
func validate(_ url: URL, expected: Int) async throws {
    let asset = AVURLAsset(url: url)
    let duration = try await asset.load(.duration)
    let tracks = try await asset.loadTracks(withMediaType: .video)
    guard tracks.count == 1, duration == CMTime(value: Int64(expected), timescale: fps),
        try await tracks[0].load(.naturalSize) == CGSize(width: width, height: height)
        else { throw Failure.validation }
    let reader = try AVAssetReader(asset: asset)
    let samples = AVAssetReaderTrackOutput(track: tracks[0], outputSettings: [kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange])
    reader.add(samples)
    guard reader.startReading() else { throw reader.error ?? Failure.validation }
    var timestamps = Set<Int64>()
    while let sample = samples.copyNextSampleBuffer() {
        let t = CMSampleBufferGetPresentationTimeStamp(sample)
        let i = CMTimeConvertScale(t, timescale: fps, method: .default).value
        guard i >= 0, i < expected, CMTime(value: i, timescale: fps) == t,
            timestamps.insert(i).inserted else { throw Failure.validation }
    }
    guard reader.status == .completed, timestamps.count == expected else { throw Failure.validation }
    print("\(url.lastPathComponent) \(width)x\(height) \(duration.seconds)s \(expected) samples at \(fps) fps")
}

do {
    let args = CommandLine.arguments
    guard args.count == (paired ? 4 : 3), let expected = Int(args[2]), expected > 0 else { throw Failure.invalidArguments }
    let url = URL(fileURLWithPath: args[1])
    try encode(url, expected: expected)
    try await validate(url, expected: expected)
} catch {
    FileHandle.standardError.write(Data("Encoder failed: \(error)\n".utf8))
    exit(1)
}
