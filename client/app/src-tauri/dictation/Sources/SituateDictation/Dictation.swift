import AVFoundation
import CoreML
import FluidAudio
import Foundation
import Network

#if os(macOS)
    import AppKit
#elseif os(iOS)
    import UIKit
#endif

private func cancellableWork<T: Sendable>(_ work: @escaping @Sendable () async throws -> T)
    async throws -> T
{
    let task = Task.detached(operation: work)
    return try await withTaskCancellationHandler {
        try await task.value
    } onCancel: {
        task.cancel()
    }
}

func loadDictationModels(from directory: URL) throws -> AsrModels {
    #if arch(x86_64)
        let configuration = MLModelConfiguration()
        configuration.computeUnits = .cpuOnly
        return try AsrModels.loadLocal(from: directory, version: .v3, configuration: configuration)
    #else
        return try AsrModels.loadLocal(from: directory, version: .v3)
    #endif
}

func isStorageFailure(_ error: NSError) -> Bool {
    if error.domain == NSCocoaErrorDomain && error.code == NSFileWriteOutOfSpaceError {
        return true
    }
    if error.domain == NSPOSIXErrorDomain && error.code == POSIXErrorCode.ENOSPC.rawValue {
        return true
    }
    if let underlying = error.userInfo[NSUnderlyingErrorKey] as? NSError {
        return isStorageFailure(underlying)
    }
    return false
}

func dictationLevel(decibels: Float) -> Float {
    guard decibels.isFinite else { return 0 }
    // A fixed floor preserves the difference between quiet and loud speech.
    return min(1, max(0, (decibels + 55) / 55))
}

@MainActor
func dictationMicrophoneAccess(
    requestAccess: () async -> Bool,
    isActive: () -> Bool,
    notifications: NotificationCenter = .default
) async throws -> Bool {
    try Task.checkCancellation()
    #if os(iOS)
        let activated = UIApplication.didBecomeActiveNotification
    #else
        let activated = NSApplication.didBecomeActiveNotification
    #endif
    let activations = notifications.notifications(named: activated).map { _ in () }
    let allowed = await requestAccess()
    try Task.checkCancellation()
    guard allowed else { return false }
    if isActive() { return true }
    for await _ in activations {
        try Task.checkCancellation()
        if isActive() { return true }
    }
    throw CancellationError()
}

public typealias DictationCallback = @convention(c) @Sendable (UnsafePointer<CChar>) -> Void

struct ModelProvisioning {
    var task: Task<Void, Never>?
    private var wifiOrEthernet = false
    private var cellular = false
    var cellularApproved = false
    var networkAvailable: Bool { wifiOrEthernet || (cellular && cellularApproved) }

    mutating func updateNetwork(wifiOrEthernet: Bool, cellular: Bool) {
        // The first path report can arrive during verification of an installed model.
        let wasAvailable = networkAvailable
        self.wifiOrEthernet = wifiOrEthernet
        self.cellular = cellular
        if wasAvailable && !networkAvailable { task?.cancel() }
    }
}

@MainActor
final class Dictation: NSObject, AVAudioRecorderDelegate {
    static let shared = Dictation()
    var callback: DictationCallback?
    private var directory: URL?
    private var source = ModelSource.huggingFace
    private var monitor: NWPathMonitor?
    private var provisioning = ModelProvisioning()
    private var recognition: Task<Void, Never>?
    private var starting: Task<Void, Never>?
    private var manager: AsrManager?
    private var recorder: AVAudioRecorder?
    private var metering: Task<Void, Never>?
    private var media: SystemMediaInterruption?
    #if os(iOS)
        private var audioSessionActive = false
    #endif
    private var operation: String?
    private var phase = "idle"
    private var discarding = false
    private var observers: [NSObjectProtocol] = []

    func emit(_ event: [String: Any]) {
        guard let data = try? JSONSerialization.data(withJSONObject: event),
            let text = String(data: data, encoding: .utf8)
        else { return }
        text.withCString { callback?($0) }
    }

    func setup(
        _ path: String, library: String, loader: String, source: ModelSource,
        callback: @escaping DictationCallback
    ) {
        guard directory == nil else { return }
        self.callback = callback
        self.source = source
        #if os(macOS)
            let transport = MacSystemMedia(library: library, loader: loader)
            media = SystemMediaInterruption { action, pid in
                await transport.command(action, pid: pid)
            }
        #endif
        AppLogger.minimumLevel = .fault
        AppLogger.mirrorsToConsole = false
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        self.directory = directory
        do {
            try FileManager.default.createDirectory(
                at: directory, withIntermediateDirectories: true,
                attributes: [.posixPermissions: 0o700])
            var excluded = directory
            var values = URLResourceValues()
            values.isExcludedFromBackup = true
            try excluded.setResourceValues(values)
            let audio = directory.appendingPathComponent("recording.caf")
            if FileManager.default.fileExists(atPath: audio.path) {
                try FileManager.default.removeItem(at: audio)
            }
        } catch {
            emit(["model": isStorageFailure(error as NSError) ? "storage" : "failed"])
            return
        }
        if source.requiresNetwork {
            let monitor = NWPathMonitor()
            self.monitor = monitor
            monitor.pathUpdateHandler = { path in
                // Tethered Wi-Fi/Ethernet exposes the local interface, not its upstream transport.
                let allowed =
                    path.status == .satisfied && !path.usesInterfaceType(.cellular)
                    && (path.usesInterfaceType(.wifi) || path.usesInterfaceType(.wiredEthernet))
                let cellular = path.status == .satisfied && path.usesInterfaceType(.cellular)
                Task { @MainActor in
                    self.provisioning.updateNetwork(wifiOrEthernet: allowed, cellular: cellular)
                    if self.provisioning.networkAvailable { self.provision() }
                }
            }
            monitor.start(queue: DispatchQueue(label: "dev.situate.dictation.network"))
        }
        #if os(macOS)
            for (center, name) in [
                (
                    NSWorkspace.shared.notificationCenter,
                    NSWorkspace.sessionDidResignActiveNotification
                ),
                (NSWorkspace.shared.notificationCenter, NSWorkspace.willSleepNotification),
                (NSWorkspace.shared.notificationCenter, NSWorkspace.screensDidSleepNotification),
            ] {
                observers.append(
                    center.addObserver(forName: name, object: nil, queue: .main) { _ in
                        MainActor.assumeIsolated {
                            if self.phase == "recording" || self.phase == "starting" {
                                self.discard(notice: "interrupted")
                            }
                        }
                    })
            }
        #elseif os(iOS)
            for name in [
                UIApplication.protectedDataWillBecomeUnavailableNotification,
                AVAudioSession.interruptionNotification,
                UIApplication.didBecomeActiveNotification,
            ] {
                observers.append(
                    NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main)
                    {
                        notification in
                        let began =
                            notification.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt
                            == AVAudioSession.InterruptionType.began.rawValue
                        MainActor.assumeIsolated {
                            guard self.phase == "recording" || self.phase == "starting" else {
                                return
                            }
                            if name == UIApplication.protectedDataWillBecomeUnavailableNotification
                                || began
                                || (name == UIApplication.didBecomeActiveNotification
                                    && self.phase == "recording"
                                    && self.recorder?.isRecording != true)
                            {
                                self.discard(notice: "interrupted")
                            }
                        }
                    })
            }
        #endif
        provision()
    }

    #if os(iOS)
        func approveCellularDownload() {
            guard manager == nil, source.requiresNetwork, !provisioning.cellularApproved else {
                return
            }
            provisioning.cellularApproved = true
            if let task = provisioning.task { task.cancel() } else { provision() }
        }
    #endif

    func provision() {
        guard provisioning.task == nil, manager == nil, let directory else { return }
        emit(["model": "checking"])
        let networkAvailable = provisioning.networkAvailable
        let allowsCellular = provisioning.cellularApproved
        let source = self.source
        provisioning.task = Task {
            do {
                let models = try await cancellableWork {
                    let modelDirectory = directory.appendingPathComponent(ModelManifest.revision)
                    let total = ModelManifest.files.reduce(Int64(0)) { $0 + $1.size }
                    var complete: Int64 = 0
                    for file in ModelManifest.files {
                        let url = modelDirectory.appendingPathComponent(file.path)
                        let base = complete
                        try await source.provision(
                            file, to: url, networkAvailable: networkAvailable,
                            allowsCellularAccess: allowsCellular
                        ) { bytes in
                            Task { @MainActor in
                                self.emit([
                                    "model": "downloading",
                                    "progress": Int(100 * (base + bytes) / total),
                                ])
                            }
                        }
                        complete += file.size
                    }
                    await self.emit(["model": "preparing"])
                    return try loadDictationModels(from: modelDirectory)
                }
                manager = AsrManager(models: models)
                provisioning.cellularApproved = false
                emit(["model": "ready", "progress": 100])
            } catch {
                if Task.isCancelled || (!networkAvailable && provisioning.networkAvailable) {
                    // A route change can interrupt local verification before any download starts.
                    provisioning.task = nil
                    provision()
                    return
                }
                let waiting =
                    (error as? URLError)?.code == .notConnectedToInternet
                    && !provisioning.networkAvailable
                let error = error as NSError
                emit([
                    "model": waiting
                        ? "waiting"
                        : isStorageFailure(error) ? "storage" : "failed"
                ])
            }
            provisioning.task = nil
        }
    }

    func start(_ id: String) {
        guard operation == nil, manager != nil, let directory else {
            emit(["id": id, "phase": "finished", "notice": "failed"])
            return
        }
        operation = id
        phase = "permission"
        emit(["id": id, "phase": phase])
        starting = Task {
            do {
                #if os(iOS)
                    let allowed = try await dictationMicrophoneAccess(
                        requestAccess: { await AVAudioApplication.requestRecordPermission() },
                        isActive: { UIApplication.shared.applicationState == .active })
                #else
                    let allowed = try await dictationMicrophoneAccess(
                        requestAccess: { await AVCaptureDevice.requestAccess(for: .audio) },
                        isActive: { NSApplication.shared.isActive })
                #endif
                guard operation == id, phase == "permission" else { return }
                guard allowed else {
                    finish(id, notice: "denied")
                    return
                }
                phase = "starting"
                #if os(iOS)
                    try await activateRecordingSession()
                    audioSessionActive = true
                    try Task.checkCancellation()
                #endif
                let url = directory.appendingPathComponent("recording.caf")
                let recorder = try await startRecording(after: media?.begin(id)) {
                    let device = try AVAudioRecorder(
                        url: url,
                        settings: [
                            AVFormatIDKey: kAudioFormatLinearPCM,
                            AVSampleRateKey: 16000,
                            AVNumberOfChannelsKey: 1,
                            AVLinearPCMBitDepthKey: 16,
                            AVLinearPCMIsFloatKey: false,
                            AVLinearPCMIsBigEndianKey: false,
                        ])
                    device.isMeteringEnabled = true
                    return device
                }
                guard phase == "starting" else {
                    recorder.stop()
                    return
                }
                self.recorder = recorder
                recorder.delegate = self
                guard recorder.isRecording else { throw CocoaError(.fileWriteUnknown) }
                phase = "recording"
                emit(["id": id, "phase": phase])
                metering = Task {
                    while !Task.isCancelled, self.operation == id, self.phase == "recording" {
                        recorder.updateMeters()
                        self.emit([
                            "id": id,
                            "level": dictationLevel(decibels: recorder.averagePower(forChannel: 0)),
                        ])
                        do { try await Task.sleep(for: .milliseconds(50)) } catch { break }
                    }
                }
            } catch { finish(id, notice: "failed") }
        }
    }

    func stop(_ id: String) {
        guard operation == id, phase == "recording", let recorder, let manager else { return }
        recorder.stop()
        self.recorder = nil
        releaseRecording(id)
        phase = "transcribing"
        emit(["id": id, "phase": phase])
        let url = recorder.url
        recognition = Task {
            do {
                let text = try await cancellableWork {
                    let file = try AVAudioFile(forReading: url)
                    guard
                        file.length
                            >= ASRConstants.minimumRequiredSamples(
                                forSampleRate: Int(file.processingFormat.sampleRate))
                    else { return "" }
                    guard file.length <= Int64(UInt32.max),
                        let buffer = AVAudioPCMBuffer(
                            pcmFormat: file.processingFormat,
                            frameCapacity: AVAudioFrameCount(file.length))
                    else { throw CocoaError(.fileReadTooLarge) }
                    try file.read(into: buffer)
                    var decoder = try TdtDecoderState()
                    return try await manager.transcribe(buffer, decoderState: &decoder).text
                }.trimmingCharacters(in: .whitespacesAndNewlines)
                guard operation == id else { return }
                if discarding {
                    finish(id)
                } else {
                    finish(id, text: text)
                }
            } catch {
                if operation == id { finish(id, notice: discarding ? nil : "failed") }
            }
            recognition = nil
        }
    }

    func discard(_ expectedId: String? = nil, notice: String? = nil) {
        guard let id = operation, expectedId == nil || expectedId == id else { return }
        if phase == "transcribing" {
            discarding = true
            recognition?.cancel()
        } else {
            finish(id, notice: notice)
        }
    }

    private func releaseRecording(_ id: String) {
        metering?.cancel()
        metering = nil
        media?.end(id)
        #if os(iOS)
            if audioSessionActive {
                audioSessionActive = false
                try? AVAudioSession.sharedInstance().setActive(
                    false, options: .notifyOthersOnDeactivation)
            }
        #endif
    }

    private func finish(_ id: String, notice: String? = nil, text: String? = nil) {
        guard operation == id, phase != "finishing" else { return }
        let setup = phase == "starting" ? starting : nil
        starting?.cancel()
        starting = nil
        phase = "finishing"
        discarding = false
        if let setup {
            media?.end(id)
            Task {
                await setup.value
                complete(id, notice: notice, text: text)
            }
        } else {
            complete(id, notice: notice, text: text)
        }
    }

    private func complete(_ id: String, notice: String?, text: String?) {
        recorder?.stop()
        releaseRecording(id)
        recorder = nil
        var event: [String: Any] = ["id": id, "phase": "finished"]
        if let notice { event["notice"] = notice }
        if let text { event["text"] = text }
        if let url = directory?.appendingPathComponent("recording.caf"),
            FileManager.default.fileExists(atPath: url.path)
        {
            do { try FileManager.default.removeItem(at: url) } catch {
                event.removeValue(forKey: "text")
                event["notice"] = "failed"
            }
        }
        Task {
            await media?.settle()
            operation = nil
            phase = "idle"
            emit(event)
        }
    }

    nonisolated func audioRecorderDidFinishRecording(
        _ recorder: AVAudioRecorder, successfully flag: Bool
    ) {
        Task { @MainActor in
            if self.recorder === recorder && self.phase == "recording" {
                self.discard(notice: "interrupted")
            }
        }
    }

    nonisolated func audioRecorderEncodeErrorDidOccur(_ recorder: AVAudioRecorder, error: Error?) {
        Task { @MainActor in if self.recorder === recorder { self.discard(notice: "interrupted") } }
    }
}

@_cdecl("situate_dictation_setup")
public func setupDictation(
    _ path: UnsafePointer<CChar>, _ library: UnsafePointer<CChar>,
    _ loader: UnsafePointer<CChar>, _ source: UnsafePointer<CChar>,
    _ callback: @escaping DictationCallback
) {
    let path = String(cString: path)
    let library = String(cString: library)
    let loader = String(cString: loader)
    let source = String(cString: source)
    let modelSource: ModelSource =
        source.isEmpty ? .huggingFace : .local(URL(fileURLWithPath: source, isDirectory: true))
    Task { @MainActor in
        Dictation.shared.setup(
            path, library: library, loader: loader, source: modelSource, callback: callback)
    }
}

@_cdecl("situate_dictation_command")
public func commandDictation(_ command: UnsafePointer<CChar>, _ id: UnsafePointer<CChar>) {
    let command = String(cString: command)
    let id = String(cString: id)
    Task { @MainActor in
        switch command {
        case "start": Dictation.shared.start(id)
        case "stop": Dictation.shared.stop(id)
        case "discard": Dictation.shared.discard(id)
        case "retry": Dictation.shared.provision()
        #if os(iOS)
            case "download": Dictation.shared.approveCellularDownload()
        #endif
        default: break
        }
    }
}
