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

    /// Asks for the next one, if there is a complication to refresh. One can be
    /// pending at a time, and asking again replaces it.
    static func schedule() {
        WidgetCenter.shared.getCurrentConfigurations { result in
            guard case .success(let placed) = result, !placed.isEmpty else { return }
            Task { @MainActor in
                WKApplication.shared().scheduleBackgroundRefresh(
                    withPreferredDate: Date().addingTimeInterval(interval),
                    userInfo: nil
                ) { _ in }
            }
        }
    }

    static func run() async {
        // First, so that a read the system cuts short does not end the chain.
        schedule()
        guard let server = WatchStore.selectedServer() else { return }
        _ = try? await WatchReader.read(server)
    }
}
