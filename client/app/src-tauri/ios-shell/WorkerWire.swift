import Foundation

@objc(SituateShellWorkerWire)
protocol ShellWorkerWire {
    func processID(reply: @escaping (Int32) -> Void)
    func terminate()
    func run(
        bookmark: Data, device: Int32, inode: UInt64, script: String,
        stdout: FileHandle, stderr: FileHandle, reply: @escaping (Int32) -> Void
    )
}
