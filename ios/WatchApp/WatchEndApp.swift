//
//  WatchEndApp.swift
//  WatchEnd Watch App
//
//  Created by lolli on 2023/9/16.
//

import SwiftUI
import WatchKit
import WidgetKit

@main
struct WatchEndApp: App {
    var body: some Scene {
        WindowGroup {
            ContentView()
        }
        .backgroundTask(.appRefresh) { _ in
            await ComplicationRefresh.run()
        }
    }
}

/// Reads the server on the watch face while the app is not open.
///
/// The complication draws what this app last stored and cannot fetch for
/// itself, so without this it shows the reading of the last visit for as long
/// as nobody pays another.
enum ComplicationRefresh {
    /// Asked for; the system runs these within a budget of its own, about four
    /// an hour for all the complications on the face.
    private static let interval: TimeInterval = 30 * 60

    /// With no complication there is nothing to read for, only one to notice
    /// that was added since.
    private static let idleInterval: TimeInterval = 2 * 60 * 60

    /// Asks for the next one. One can be pending at a time, and asking again
    /// replaces it. Awaits WatchKit's completion so background tasks do not
    /// suspend before the XPC scheduling request lands.
    @MainActor
    static func schedule(after delay: TimeInterval = interval) async {
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            WKApplication.shared().scheduleBackgroundRefresh(
                withPreferredDate: Date().addingTimeInterval(delay),
                userInfo: nil
            ) { _ in
                continuation.resume()
            }
        }
    }

    static func run() async {
        // First, so that a read that fails at once, or that the system cuts
        // short, does not end the chain.
        await schedule()
        guard await hasComplication(), let server = WatchStore.selectedServer() else {
            await schedule(after: idleInterval)
            return
        }
        _ = try? await WatchReader.read(server)
    }

    /// True as well when the system does not say.
    private static func hasComplication() async -> Bool {
        await withCheckedContinuation { continuation in
            WidgetCenter.shared.getCurrentConfigurations { result in
                switch result {
                case .success(let placed): continuation.resume(returning: !placed.isEmpty)
                case .failure: continuation.resume(returning: true)
                }
            }
        }
    }
}
