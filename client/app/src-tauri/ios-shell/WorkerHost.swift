import Darwin
import ExtensionFoundation
import Foundation
import UIKit

extension AppExtensionPoint {
    @Definition
    static var situateShell: AppExtensionPoint { Name("SituateShell") }
}

private enum WorkerEvent: Sendable {
    case ready, cancelled, backgrounded, failed, exited
    case result(Int32)
}

private final class WorkerJob: @unchecked Sendable {
    let (events, signal) = AsyncStream<WorkerEvent>.makeStream()
    @MainActor private(set) var backgrounded = false
    @MainActor private var observer: NSObjectProtocol?
    @MainActor private var activity = UIBackgroundTaskIdentifier.invalid

    func cancel() { signal.yield(.cancelled) }

    @MainActor
    func observeBackground() {
        let app = UIApplication.shared
        guard app.applicationState != .background else {
            stopForBackground()
            return
        }
        observer = NotificationCenter.default.addObserver(
            forName: UIApplication.didEnterBackgroundNotification, object: app, queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.stopForBackground() }
        }
        activity = app.beginBackgroundTask(withName: "Finish workspace changes") { [weak self] in
            MainActor.assumeIsolated {
                self?.stopForBackground()
                self?.endActivity()
            }
        }
    }

    @MainActor
    private func stopForBackground() {
        guard !backgrounded else { return }
        backgrounded = true
        signal.yield(.backgrounded)
    }

    @MainActor
    func endActivity() {
        if let observer {
            NotificationCenter.default.removeObserver(observer)
            self.observer = nil
        }
        if activity != .invalid {
            UIApplication.shared.endBackgroundTask(activity)
            activity = .invalid
        }
    }
}

private struct WorkspaceGrant {
    let bookmark: Data
    let device: Int32
    let inode: UInt64

    init?(_ directory: URL) {
        var identity = stat()
        guard lstat(directory.path, &identity) == 0, (identity.st_mode & S_IFMT) == S_IFDIR,
            let bookmark = try? directory.bookmarkData(
                options: [], includingResourceValuesForKeys: nil,
                relativeTo: nil)
        else { return nil }
        self.bookmark = bookmark
        self.device = identity.st_dev
        self.inode = identity.st_ino
    }
}

private let workerName = "SituateShellWorker.appex"
private var workerIdentifier: String? { Bundle.main.bundleIdentifier.map { $0 + ".shell-worker" } }

@MainActor
private func runWorker(
    job: WorkerJob, grant: WorkspaceGrant, script: String,
    stdout: FileHandle, stderr: FileHandle
) async -> Int32 {
    if job.backgrounded { return -3 }
    guard let identifier = workerIdentifier,
        let monitor = try? await AppExtensionPoint.Monitor(appExtensionPoint: .situateShell),
        let identity = monitor.identities.first(where: { $0.bundleIdentifier == identifier }),
        let process = try? await AppExtensionProcess(
            configuration: .init(appExtensionIdentity: identity))
    else { return -1 }
    defer { process.invalidate() }
    guard let connection = try? process.makeXPCConnection() else { return -1 }
    defer { connection.invalidate() }
    let signal = job.signal
    let (identifiers, pidReply) = AsyncStream<Int32>.makeStream(
        bufferingPolicy: .bufferingOldest(1))
    connection.remoteObjectInterface = NSXPCInterface(with: ShellWorkerWire.self)
    connection.invalidationHandler = {
        signal.yield(.failed)
        pidReply.finish()
    }
    connection.resume()
    guard
        let worker = connection.remoteObjectProxyWithErrorHandler({ _ in
            signal.yield(.failed)
            pidReply.finish()
        }) as? ShellWorkerWire
    else { return -1 }
    worker.processID {
        pidReply.yield($0)
        pidReply.finish()
    }
    let pidDeadline = Task {
        try? await Task.sleep(for: .seconds(5))
        pidReply.finish()
    }
    var pidIterator = identifiers.makeAsyncIterator()
    let found = await pidIterator.next()
    pidDeadline.cancel()
    guard let pid = found, pid > 1, pid != getpid() else { return -1 }
    let exitSource = DispatchSource.makeProcessSource(
        identifier: pid, eventMask: .exit, queue: .global())
    exitSource.setRegistrationHandler { signal.yield(.ready) }
    exitSource.setEventHandler { signal.yield(.exited) }
    exitSource.resume()
    defer { exitSource.cancel() }

    let registrationDeadline = Task {
        do {
            try await Task.sleep(for: .seconds(5))
            signal.yield(.failed)
        } catch {}
    }
    defer { registrationDeadline.cancel() }
    var dispatched = false
    var stopping = false
    var status: Int32 = -2
    for await event in job.events {
        switch event {
        case .ready:
            registrationDeadline.cancel()
            if job.backgrounded { return -3 }
            dispatched = true
            worker.run(
                bookmark: grant.bookmark, device: grant.device, inode: grant.inode, script: script,
                stdout: stdout, stderr: stderr
            ) { signal.yield(.result($0)) }
        case .result(let code):
            if !stopping { status = code }
        case .cancelled:
            if status != -3 { status = 130 }
            if !dispatched { return status }
        case .backgrounded:
            status = -3
            if !dispatched { return status }
        case .failed:
            if !dispatched { return -1 }
        case .exited:
            return status
        }
        // A reply or XPC disconnect is not proof that the process can no longer write.
        if case .ready = event { continue }
        if !stopping {
            stopping = true
            worker.terminate()
        }
    }
    preconditionFailure("Worker event stream ended before process exit")
}

@objc(SituateShellWorkerHost)
final class ShellWorkerHost: NSObject {
    @objc static func available() -> Int32 {
        guard let identifier = workerIdentifier,
            Bundle(url: Bundle.main.bundleURL.appendingPathComponent("Extensions/" + workerName))?
                .bundleIdentifier == identifier
        else { return 0 }
        return 1
    }

    @objc static func create() -> UnsafeMutableRawPointer? {
        guard !Thread.isMainThread else { return nil }
        let job = WorkerJob()
        let ready = DispatchSemaphore(value: 0)
        Task { @MainActor in
            job.observeBackground()
            ready.signal()
        }
        ready.wait()
        return Unmanaged.passRetained(job).toOpaque()
    }

    @objc(destroy:)
    static func destroy(_ handle: UnsafeMutableRawPointer) {
        let job = Unmanaged<WorkerJob>.fromOpaque(handle).takeRetainedValue()
        Task { @MainActor in job.endActivity() }
    }

    @objc(cancel:)
    static func cancel(_ handle: UnsafeMutableRawPointer) {
        Unmanaged<WorkerJob>.fromOpaque(handle).takeUnretainedValue().cancel()
    }

    @objc(run:cwd:script:output:errors:)
    static func run(
        _ handle: UnsafeMutableRawPointer, _ cwd: UnsafePointer<CChar>,
        _ script: UnsafePointer<CChar>,
        _ output: Int32, _ errors: Int32
    ) -> Int32 {
        let stdout = FileHandle(fileDescriptor: output, closeOnDealloc: true)
        let stderr = FileHandle(fileDescriptor: errors, closeOnDealloc: true)
        defer {
            try? stdout.close()
            try? stderr.close()
        }
        guard let path = String(validatingUTF8: cwd), let source = String(validatingUTF8: script),
            let grant = WorkspaceGrant(URL(fileURLWithPath: path, isDirectory: true))
        else { return -1 }
        let job = Unmanaged<WorkerJob>.fromOpaque(handle).takeUnretainedValue()
        let done = DispatchSemaphore(value: 0)
        // Rust calls this on its shell runner thread, never the main actor.
        nonisolated(unsafe) var status: Int32 = -1
        Task { @MainActor in
            status = await runWorker(
                job: job, grant: grant, script: source, stdout: stdout, stderr: stderr)
            done.signal()
        }
        done.wait()
        return status
    }
}
