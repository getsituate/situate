import AVFoundation
import Foundation

protocol RecordingDevice {
    func prepareToRecord() -> Bool
    func record() -> Bool
    func stop()
}

extension AVAudioRecorder: RecordingDevice {}

@concurrent
func startRecording<Device: RecordingDevice>(
    after pause: Task<Void, Never>?, makeDevice: @Sendable () throws -> Device
) async throws -> sending Device {
    try Task.checkCancellation()
    let device = try makeDevice()
    do {
        guard device.prepareToRecord() else { throw CocoaError(.fileWriteUnknown) }
        await pause?.value
        try Task.checkCancellation()
        guard device.record() else { throw CocoaError(.fileWriteUnknown) }
        try Task.checkCancellation()
        return device
    } catch {
        device.stop()
        throw error
    }
}

#if os(iOS)
    @concurrent
    func activateRecordingSession() async throws {
        let session = AVAudioSession.sharedInstance()
        try session.setCategory(.record, mode: .measurement)
        try session.setActive(true)
    }
#endif
