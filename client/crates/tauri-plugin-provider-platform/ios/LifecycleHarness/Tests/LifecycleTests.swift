import XCTest

final class LifecycleTests: XCTestCase {
    private func start(_ app: XCUIApplication, button identifier: String = "start") {
        app.launch()
        app.buttons[identifier].tap()
        let proceed = NSPredicate(format: "label IN %@", ["Continue", "Fortfahren"])
        let button = app.alerts.buttons.matching(proceed).firstMatch
        if button.waitForExistence(timeout: 5) { button.tap() }
        let system = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        let confirmation = system.alerts.buttons.matching(proceed).firstMatch
        if confirmation.waitForExistence(timeout: 2) { confirmation.tap() }
    }

    func testDelayedRustLoopbackWhileSystemAuthenticationIsVisible() {
        let app = XCUIApplication()
        start(app)
        XCTAssertTrue(app.staticTexts["Synthetic delayed sign-in"].waitForExistence(timeout: 10))
        XCTAssertTrue(app.staticTexts["Passed delayed Rust loopback"].waitForExistence(timeout: 55))
    }

    func testSystemBrowserCancellationIsNotSuccess() {
        let app = XCUIApplication()
        start(app)
        XCTAssertTrue(app.staticTexts["Synthetic delayed sign-in"].waitForExistence(timeout: 10))
        let cancel = app.buttons.matching(
            NSPredicate(format: "label IN %@", ["Cancel", "Abbrechen"])
        ).firstMatch
        XCTAssertTrue(cancel.waitForExistence(timeout: 10))
        cancel.tap()
        XCTAssertTrue(app.staticTexts["Cancelled"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.staticTexts["Passed delayed Rust loopback"].exists)
    }

    func testSystemBrowserReturnsSyntheticCallbackURL() {
        let app = XCUIApplication()
        start(app, button: "callback")
        let callback = app.links["Return synthetic callback"]
        XCTAssertTrue(callback.waitForExistence(timeout: 10))
        callback.tap()
        XCTAssertTrue(app.staticTexts["Passed synthetic callback"].waitForExistence(timeout: 10))
    }

    func testSyntheticKeychainRoundtripInIsolatedAppBundle() {
        let app = XCUIApplication()
        app.launch()
        app.buttons["keychain"].tap()
        XCTAssertTrue(
            app.staticTexts["Passed isolated Keychain roundtrip"].waitForExistence(timeout: 10),
            app.staticTexts["status"].label)
    }
}
