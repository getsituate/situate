import Foundation
import Testing

@testable import SituateDictation

private struct TestDevice: RecordingDevice {
    let events: AsyncStream<String>.Continuation

    func prepareToRecord() -> Bool {
        #expect(!Thread.isMainThread)
        events.yield("prepared")
        return true
    }

    func record() -> Bool {
        #expect(!Thread.isMainThread)
        events.yield("recording")
        return true
    }

    func stop() {
        events.yield("stopped")
    }
}

@MainActor
@Test(.timeLimit(.minutes(1)), arguments: [false, true])
func preparesOffMainWhileMediaPausesAndHonorsDiscard(discard: Bool) async throws {
    let (events, output) = AsyncStream<String>.makeStream()
    let (pause, release) = AsyncStream<Void>.makeStream()
    let media = SystemMediaInterruption { _, _ in
        for await _ in pause {}
        output.yield("paused")
        return nil
    }
    let start = Task {
        try await startRecording(after: media.begin("first")) {
            #expect(!Thread.isMainThread)
            return TestDevice(events: output)
        }
    }
    var steps = events.makeAsyncIterator()
    #expect(await steps.next() == "prepared")
    if discard { start.cancel() }
    release.finish()
    if discard {
        await #expect(throws: CancellationError.self) { try await start.value }
    } else {
        _ = try await start.value
    }
    output.finish()
    #expect(await steps.next() == "paused")
    #expect(await steps.next() == (discard ? "stopped" : "recording"))
    #expect(await steps.next() == nil)
}
