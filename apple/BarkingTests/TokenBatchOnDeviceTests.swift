import XCTest
@testable import BarkingKit

/// Anti-abuse plan 10.3: a token batch measured on a phone, against the
/// network the build carries (`BARKING_BOOTSTRAP_NODES`). Opt-in: it makes a
/// throwaway identity in a temporary directory, so the identity of the app
/// is left alone, and asks the production gate for one batch.
///
///     TEST_RUNNER_BARKING_MEASURE_BATCH=1 xcodebuild test -testPlan Unit \
///       -destination 'platform=iOS,id=<udid>' \
///       -only-testing:BarkingTests/TokenBatchOnDeviceTests …
///
/// The batch prints as a `BATCH` line. The Rust core is the one the
/// xcframework was built with: `--release` for a figure worth recording.
final class TokenBatchOnDeviceTests: XCTestCase {
    func testMeasureATokenBatch() throws {
        guard ProcessInfo.processInfo.environment["BARKING_MEASURE_BATCH"] == "1" else {
            throw XCTSkip("set BARKING_MEASURE_BATCH=1 to ask the gate for a batch")
        }
        let nodes = BootstrapNodes.entries(info: Bundle.main.infoDictionary ?? [:])
            .map { DefaultNode(id: $0.id, addr: $0.addr) }
        XCTAssertFalse(nodes.isEmpty, "the build carries no bootstrap node (Local.xcconfig)")

        let dir = FileManager.default.temporaryDirectory.appending(path: "batch-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        var key = Data(count: 32)
        _ = key.withUnsafeMutableBytes { SecRandomCopyBytes(kSecRandomDefault, 32, $0.baseAddress!) }
        let config = DeviceConfig(dbPath: dir.appending(path: "db").path, lockPath: dir.appending(path: "lock").path,
                                  dbKey: key, lockTimeoutMs: 5_000, allowPrivate: false, attachmentsDir: "")
        let device = try createDevice(config: config, deviceName: "batch").device
        try device.addDefaultNodes(entries: nodes)

        // A token request is signed with the identity's stamp: the app
        // searches it in slices after onboarding.
        let stampStart = Date()
        while try !device.computeStamp(budgetMs: Budget.stampSliceMs).ready {}
        print("STAMP ms=\(Int(Date().timeIntervalSince(stampStart) * 1000))")

        // The first sync brings the bulletin, then asks at once; more cover
        // a bulletin that came late.
        var record: BenchRecord?
        for _ in 0..<3 where record == nil {
            let summary = try device.sync(deadlineMs: 20_000)
            print("SYNC up=\(summary.networkUp) admission=\(String(describing: summary.admission))")
            record = BenchRecord.admission(summary)
        }
        let r = try XCTUnwrap(record, "no token request in three syncs")
        print("BATCH device=\(r.device) outcome=\(r.outcome) wall_ms=\(r.totalMs) compute_ms=\(r.computeMs ?? 0) up_bytes=\(r.upBytes ?? 0) down_bytes=\(r.downBytes ?? 0)")
        XCTAssertEqual(r.outcome, "issued")
    }
}
