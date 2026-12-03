import Darwin
import ExtensionFoundation
import Foundation

@main
struct SituateShellWorker: AppExtension {
    @AppExtensionPoint.Bind
    var extensionPoint: AppExtensionPoint {
        #if SITUATE_TESTFLIGHT
            AppExtensionPoint.Identifier(host: "com.getsituate.app", name: "SituateShell")
        #else
            AppExtensionPoint.Identifier(host: "dev.situate.client.smoke", name: "SituateShell")
        #endif
    }

    var configuration: some AppExtensionConfiguration { WorkerConfiguration() }
}

private struct WorkerConfiguration: AppExtensionConfiguration {
    private static let admission = NSLock()
    nonisolated(unsafe) private static var connected = false

    nonisolated func accept(connection: NSXPCConnection) -> Bool {
        let admitted = Self.admission.withLock {
            guard !Self.connected else { return false }
            Self.connected = true
            return true
        }
        guard admitted else { return false }
        let worker = ShellCommand()
        connection.exportedInterface = NSXPCInterface(with: ShellWorkerWire.self)
        connection.exportedObject = worker
        // Work must not survive the host that owns the workspace mutation window.
        connection.invalidationHandler = { worker.terminate() }
        connection.resume()
        return true
    }
}

private final class ShellCommand: NSObject, ShellWorkerWire {
    private let admission = NSLock()
    private var started = false

    func processID(reply: @escaping (Int32) -> Void) {
        reply(getpid())
    }

    func terminate() {
        Darwin.kill(getpid(), SIGKILL)
    }

    func run(
        bookmark: Data, device: Int32, inode: UInt64, script: String,
        stdout: FileHandle, stderr: FileHandle, reply: @escaping (Int32) -> Void
    ) {
        let admitted = admission.withLock {
            guard !started else { return false }
            started = true
            return true
        }
        guard admitted else {
            reply(-1)
            return
        }
        Thread.detachNewThread {
            reply(
                Self.execute(
                    bookmark: bookmark, device: device, inode: inode, script: script,
                    stdout: stdout, stderr: stderr))
        }
    }

    private static func execute(
        bookmark: Data, device: Int32, inode: UInt64, script: String,
        stdout: FileHandle, stderr: FileHandle
    ) -> Int32 {
        defer {
            try? stdout.close()
            try? stderr.close()
        }
        var stale = false
        guard
            let directory = try? URL(
                resolvingBookmarkData: bookmark,
                options: [.withoutUI, .withoutImplicitStartAccessing], relativeTo: nil,
                bookmarkDataIsStale: &stale)
        else { return -1 }
        let scoped = directory.startAccessingSecurityScopedResource()
        defer { if scoped { directory.stopAccessingSecurityScopedResource() } }
        var identity = stat()
        // A cross-process bookmark can report stale even when it resolves to the same directory.
        guard lstat(directory.path, &identity) == 0, (identity.st_mode & S_IFMT) == S_IFDIR,
            identity.st_dev == device, identity.st_ino == inode
        else { return -1 }
        let source = FileManager.default.temporaryDirectory.appendingPathComponent(
            UUID().uuidString)
        guard !source.path.contains("\""), !source.path.contains("\\"),
            !source.path.unicodeScalars.contains(where: CharacterSet.controlCharacters.contains)
        else { return -1 }
        do { try Data(script.utf8).write(to: source, options: [.withoutOverwriting]) } catch {
            return -1
        }
        defer { try? FileManager.default.removeItem(at: source) }
        guard let job = situate_ios_shell_create() else { return -1 }
        defer { situate_ios_shell_destroy(job) }
        let output = dup(stdout.fileDescriptor)
        guard output >= 0 else { return -1 }
        let errors = dup(stderr.fileDescriptor)
        guard errors >= 0 else {
            Darwin.close(output)
            return -1
        }
        return situate_ios_shell_run(job, directory.path, "dash \"\(source.path)\"", output, errors)
    }
}
