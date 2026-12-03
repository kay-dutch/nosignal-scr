// Encode raw 32-bit BGRA frames from stdin into an H.264 MP4.
//
//   swiftc -O scripts/bgra2mp4.swift -o /tmp/bgra2mp4
//   nosignal --record - --size 1920x1080 --fps 30 --seconds 120 | /tmp/bgra2mp4 1920 1080 30 demo.mp4
//
import AVFoundation
import Foundation

let args = CommandLine.arguments
guard args.count == 5, let width = Int(args[1]), let height = Int(args[2]), let fps = Int32(args[3]) else {
    FileHandle.standardError.write("usage: bgra2mp4 <width> <height> <fps> <out.mp4>\n".data(using: .utf8)!)
    exit(2)
}
let url = URL(fileURLWithPath: args[4])
try? FileManager.default.removeItem(at: url)

let writer = try! AVAssetWriter(outputURL: url, fileType: .mp4)
let settings: [String: Any] = [
    AVVideoCodecKey: AVVideoCodecType.h264,
    AVVideoWidthKey: width,
    AVVideoHeightKey: height,
    AVVideoCompressionPropertiesKey: [
        AVVideoAverageBitRateKey: 16_000_000,
        AVVideoProfileLevelKey: AVVideoProfileLevelH264HighAutoLevel,
        AVVideoMaxKeyFrameIntervalKey: fps * 2,
        AVVideoExpectedSourceFrameRateKey: fps,
    ],
]
let input = AVAssetWriterInput(mediaType: .video, outputSettings: settings)
input.expectsMediaDataInRealTime = false
let adaptor = AVAssetWriterInputPixelBufferAdaptor(assetWriterInput: input, sourcePixelBufferAttributes: [
    kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA,
    kCVPixelBufferWidthKey as String: width,
    kCVPixelBufferHeightKey as String: height,
])
writer.add(input)
guard writer.startWriting() else { fatalError("cannot start writing: \(String(describing: writer.error))") }
writer.startSession(atSourceTime: .zero)

let frameBytes = width * height * 4
let stdin = FileHandle.standardInput
var frame: Int64 = 0
var pending = Data()
while true {
    while pending.count < frameBytes {
        let chunk = stdin.readData(ofLength: frameBytes - pending.count)
        if chunk.isEmpty { break }
        pending.append(chunk)
    }
    if pending.count < frameBytes { break }
    while !input.isReadyForMoreMediaData { usleep(2000) }
    guard let pool = adaptor.pixelBufferPool else { fatalError("no pixel buffer pool") }
    var pb: CVPixelBuffer?
    CVPixelBufferPoolCreatePixelBuffer(nil, pool, &pb)
    guard let buffer = pb else { fatalError("no pixel buffer") }
    CVPixelBufferLockBaseAddress(buffer, [])
    let dst = CVPixelBufferGetBaseAddress(buffer)!
    let stride = CVPixelBufferGetBytesPerRow(buffer)
    pending.withUnsafeBytes { (src: UnsafeRawBufferPointer) in
        let s = src.baseAddress!
        if stride == width * 4 {
            memcpy(dst, s, frameBytes)
        } else {
            for y in 0..<height { memcpy(dst + y * stride, s + y * width * 4, width * 4) }
        }
    }
    CVPixelBufferUnlockBaseAddress(buffer, [])
    let t = CMTime(value: frame, timescale: fps)
    if !adaptor.append(buffer, withPresentationTime: t) { fatalError("append failed: \(String(describing: writer.error))") }
    frame += 1
    pending.removeAll(keepingCapacity: true)
}
input.markAsFinished()
let done = DispatchSemaphore(value: 0)
writer.finishWriting { done.signal() }
done.wait()
if writer.status != .completed { fatalError("writer failed: \(String(describing: writer.error))") }
print("wrote \(args[4]): \(frame) frames, \(Double(frame) / Double(fps))s")
