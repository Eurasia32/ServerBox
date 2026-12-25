//
//  ContentView.swift
//  WatchEnd Watch App
//
//  Created by lolli on 2023/9/16.
//
//  Two axes, and which is which is the whole navigation model:
//
//  - **Vertical** pages between servers. The Digital Crown drives it, which is
//    the one input a watch has that a finger does not have to cover the screen
//    to use — and moving between servers is the thing done most often.
//  - **Horizontal** pages between one server's charts. Swiping across stays
//    within the machine being looked at, so the gesture never changes two
//    things at once.
//
//  Both selections are persisted, because the complication shows whatever the
//  app was last on and the app is where that gets decided.
//

import Charts
import SwiftUI
import WidgetKit

struct ContentView: View {
    /// `@StateObject`, not `@ObservedObject`: this view is a struct that
    /// SwiftUI re-initialises freely, and an observed object created inline is
    /// rebuilt with it — which used to hand `WCSession.default.delegate` to a
    /// new instance and release the old one mid-flight, losing updates.
    @StateObject private var mgr = PhoneConnMgr()

    @State private var serverIndex: Int = 0

    @Environment(\.scenePhase) private var scenePhase

    var body: some View {
        Group {
            if mgr.servers.isEmpty {
                EmptyHint()
            } else {
                TabView(selection: $serverIndex) {
                    // Identified by server, not by index: pages keep their own
                    // load state, and index identity would show one server's
                    // numbers under another's name after the list changes.
                    ForEach(Array(mgr.servers.enumerated()), id: \.element.id) { index, server in
                        ServerPage(server: server).tag(index)
                    }
                }
                .tabViewStyle(.verticalPage)
            }
        }
        .onAppear { serverIndex = storedIndex() }
        // Followed by id, not by position. The list is ordered by name and the
        // phone republishes it on every change, so renaming a server reorders
        // it — and holding a bare index would leave the page on whatever
        // machine had moved into that slot.
        .onChange(of: mgr.servers) { _ in serverIndex = storedIndex() }
        .onChange(of: scenePhase) { phase in
            if phase == .background {
                Task { await ComplicationRefresh.schedule() }
            }
        }
        .onChange(of: serverIndex) { newValue in
            // The complication shows whichever server the user last looked at.
            WatchStore.selectedServerId =
                mgr.servers.indices.contains(newValue)
                    ? mgr.servers[newValue].id
                    : nil
            WidgetCenter.shared.reloadAllTimelines()
        }
    }

    /// Where the remembered server sits in the list as it stands now.
    private func storedIndex() -> Int {
        guard !mgr.servers.isEmpty else { return 0 }
        if let id = WatchStore.selectedServerId,
           let found = mgr.servers.firstIndex(where: { $0.id == id }) {
            return found
        }
        // Gone from the list, or nothing remembered yet.
        return 0
    }
}

private struct EmptyHint: View {
    var body: some View {
        VStack(spacing: 7) {
            Image(systemName: "exclamationmark.triangle.fill")
            Text("No server with a monitor agent yet. Add one in the iOS app.")
                .font(.system(.footnote, design: .monospaced))
                .multilineTextAlignment(.center)
            Link("View help", destination: helpUrl).font(.footnote)
        }
        .padding(.horizontal, 7)
    }
}

// MARK: - One server

struct ServerPage: View {
    let server: WatchServer

    private enum LoadState: Equatable {
        case loading
        case loaded(WatchSnapshot)
        /// Never read, and why. A read that fails later leaves the last
        /// reading where it is, with `failure` beside it.
        case failed(String)
    }

    @State private var state: LoadState = .loading
    @State private var chart: WatchChart = .overview
    @State private var onScreen = false
    /// Why the reading shown is not newer.
    @State private var failure: String?
    /// The server being read, so that two reasons to read it make one request.
    @State private var reading: String?
    /// Asked for again meanwhile: a request the watch was put to sleep in
    /// fails once it is awake, and says nothing about the network it has now.
    @State private var readAgain = false

    @Environment(\.scenePhase) private var scenePhase

    var body: some View {
        content
            // Re-runs when the page is reused for a different server, which is
            // the only way a value-identified page can change servers.
            .task(id: server.id) { await load() }
            .onAppear {
                chart = WatchStore.selectedChart
                onScreen = true
            }
            .onDisappear { onScreen = false }
            // `task` runs when the page appears, which a wrist raised an hour
            // later does not make it do.
            .onChange(of: scenePhase) { phase in
                if phase == .active, onScreen { Task { await reloadIfOld() } }
            }
            .onChange(of: chart) { newValue in
                WatchStore.selectedChart = newValue
                WidgetCenter.shared.reloadAllTimelines()
            }
    }

    @ViewBuilder
    private var content: some View {
        switch state {
        case .loading:
            // Not inside the chart pager: there is nothing to page through
            // yet, and an empty carousel of five blank charts reads as five
            // broken ones.
            VStack(spacing: 7) {
                Text(server.name)
                    .font(.system(.headline, design: .monospaced))
                    .lineLimit(1)
                ProgressView()
            }
        case .failed(let message):
            VStack(alignment: .leading, spacing: 5) {
                HStack {
                    Text(server.name)
                        .font(.system(.headline, design: .monospaced))
                        .lineLimit(1)
                    Spacer()
                    RefreshButton { await load() }
                }
                Text(message)
                    .font(.system(.caption2, design: .monospaced))
                    .foregroundStyle(.secondary)
                    .lineLimit(4)
                Link("View help", destination: helpUrl).font(.caption2)
            }
            .padding(.horizontal, 9)
        case .loaded(let snapshot):
            TabView(selection: $chart) {
                ForEach(WatchChart.allCases) { page in
                    ChartPage(
                        snapshot: snapshot,
                        failure: failure,
                        chart: page,
                        reload: { await load() }
                    )
                    .tag(page)
                }
            }
            .tabViewStyle(.page)
        }
    }

    private func reloadIfOld() async {
        if failure == nil,
           case .loaded(let snapshot) = state {
            let age = Date().timeIntervalSince(snapshot.updatedAt)
            if age >= 0 && age < 60 {
                return
            }
        }
        await load()
    }

    private func load() async {
        guard reading != server.id else {
            readAgain = true
            return
        }
        reading = server.id
        defer { reading = nil }

        // Show the last reading rather than a spinner when there is one, and
        // adopt a fresher background-refreshed snapshot if one landed meanwhile.
        if let cached = WatchStore.snapshot(id: server.id) {
            switch state {
            case .loading:
                state = .loaded(cached)
            case .loaded(let current) where cached.updatedAt > current.updatedAt:
                state = .loaded(cached)
            default:
                break
            }
        }

        repeat {
            readAgain = false
            do {
                state = .loaded(try await WatchReader.read(server))
                failure = nil
            } catch {
                if Task.isCancelled { return }
                failure = error.localizedDescription
            }
        } while readAgain && failure != nil

        if case .loaded = state { return }
        if let failure { state = .failed(failure) }
    }
}

enum WatchReader {
    /// Reads [server] once, stores it, and has the complication draw it.
    static func read(_ server: WatchServer) async throws -> WatchSnapshot {
        let (reading, history) = try await MonitorClient.shared(for: server).load()
        let snapshot = WatchSnapshot(
            serverId: server.id,
            name: reading.name.isEmpty ? server.name : reading.name,
            updatedAt: Date(),
            cpu: reading.cpu,
            mem: reading.mem,
            disk: reading.disk,
            memText: reading.memText,
            diskText: reading.diskText,
            netText: reading.netText,
            uptime: reading.uptime,
            cpuSeries: history.tailValues(\.cpu),
            memSeries: history.tailValues(\.memory),
            netRxSeries: history.tailValues(\.net_rx_speed),
            netTxSeries: history.tailValues(\.net_tx_speed),
            diskSeries: history.tailValues(\.disk)
        )
        WatchStore.setSnapshot(snapshot)
        WidgetCenter.shared.reloadAllTimelines()
        return snapshot
    }
}

private extension Array where Element == HistoryPoint {
    /// The most recent points of one series, oldest first.
    func tailValues(_ key: KeyPath<HistoryPoint, Double>) -> [Double] {
        suffix(WatchSnapshot.maxSeriesPoints).map { $0[keyPath: key] }
    }
}

// MARK: - One chart

private struct ChartPage: View {
    let snapshot: WatchSnapshot
    let failure: String?
    let chart: WatchChart
    let reload: () async -> Void

    /// Two shapes, because the pages are two different things.
    ///
    /// The overview is a list, and how tall it comes out depends on what is in
    /// it — a long uptime, a larger text size — so it scrolls. A metric page is
    /// one number and one chart, and should be measured *from* the page rather
    /// than against it: a chart with a height written into it overflowed a 40mm
    /// watch, pushing the timestamp half off the bottom, and would leave a band
    /// of empty screen on a 49mm one.
    var body: some View {
        if chart == .overview {
            ScrollView { overview }
        } else {
            metric.frame(maxHeight: .infinity, alignment: .top)
        }
    }

    /// Which server this is, its four numbers, and when they were read.
    private var overview: some View {
        VStack(alignment: .leading, spacing: 7) {
            HStack(spacing: 4) {
                // The server name, not the chart's: the vertical axis is the
                // one that is easy to lose track of, since paging with the
                // crown moves without anything being touched.
                Text(snapshot.name)
                    .font(.system(.headline, design: .monospaced))
                    .lineLimit(1)
                Spacer(minLength: 0)
                RefreshButton(reload: reload)
            }
            MetricRow(icon: "cpu", label: "CPU", value: MetricRow.percent(snapshot.cpu))
            MetricRow(icon: "memorychip", label: "Mem", value: MetricRow.percent(snapshot.mem))
            MetricRow(icon: "externaldrive", label: "Disk", value: MetricRow.percent(snapshot.disk))
            // A row like the three above it rather than a bare `Label`.
            // Without a label and a right-hand value it wrapped onto two
            // lines and read as a caption that had come loose from the
            // list, which is what it looked like on a 40mm watch.
            MetricRow(icon: "network", label: "Net", value: snapshot.netText)
            if let uptime = snapshot.uptime, !uptime.isEmpty {
                Text(uptime)
                    .font(.system(size: 10, design: .monospaced))
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }
            Text(snapshot.updatedAt, format: updatedFormat)
                .font(.system(size: 10, design: .monospaced))
                .foregroundStyle(.secondary)
            if let failure {
                Text(failure)
                    .font(.system(size: 10, design: .monospaced))
                    .foregroundStyle(.orange)
                    .lineLimit(3)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 9)
    }

    /// The time of the reading, and its day once that is not today.
    private var updatedFormat: Date.FormatStyle {
        let time = Date.FormatStyle.dateTime.hour().minute()
        return Calendar.current.isDateInToday(snapshot.updatedAt) ? time : time.month().day()
    }

    /// One metric: what it is, what it reads, and where it has been.
    ///
    /// No server name and no timestamp. Both are on the overview, one swipe
    /// away, and on a 40mm watch they cost two of the six lines this page has
    /// — spent saying which machine is being looked at, on a page reached by
    /// swiping sideways *within* that machine. The chart is why anyone comes
    /// here, and it gets what they were using.
    private var metric: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 5) {
                Image(systemName: chart.icon)
                    .font(.system(size: 14))
                    .foregroundStyle(.secondary)
                Text(primary)
                    .font(.system(size: 28, weight: .semibold, design: .monospaced))
                    .lineLimit(1)
                    .minimumScaleFactor(0.5)
                Spacer(minLength: 4)
                // That there is a reason; the overview has room to say it.
                if failure != nil {
                    Image(systemName: "exclamationmark.triangle")
                        .font(.system(size: 12))
                        .foregroundStyle(.orange)
                }
                RefreshButton(reload: reload)
            }
            if let secondary {
                Text(secondary)
                    .font(.system(size: 12, design: .monospaced))
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .minimumScaleFactor(0.7)
            }
            chartView
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 9)
    }

    /// The number the page is about, at headline size.
    private var primary: String {
        switch chart {
        case .overview: return ""
        case .cpu: return MetricRow.percent(snapshot.cpu)
        case .memory: return MetricRow.percent(snapshot.mem)
        case .disk: return MetricRow.percent(snapshot.disk)
        case .network: return netParts.map { "↓ \($0.rx)" } ?? snapshot.netText
        }
    }

    /// What else is worth saying, or nothing — CPU is a percentage and its
    /// trend, and a line held open for a detail it does not have would only
    /// push the chart down.
    private var secondary: String? {
        switch chart {
        case .overview, .cpu: return nil
        case .memory: return snapshot.memText
        case .disk: return snapshot.diskText
        case .network: return netParts.map { "↑ \($0.tx)" }
        }
    }

    /// `netText` is "<received> / <sent>" — see `MonitorClient`, which is in
    /// this target and builds it.
    ///
    /// Split rather than shown whole: two byte counts at headline size do not
    /// fit across a 40mm watch, and shrinking them until they do makes the
    /// page's own number the smallest thing on it. A string this does not
    /// recognise falls back to being shown whole, which is what the overview
    /// row does with it anyway.
    private var netParts: (rx: String, tx: String)? {
        let parts = snapshot.netText.components(separatedBy: " / ")
        guard parts.count == 2 else { return nil }
        return (parts[0], parts[1])
    }

    @ViewBuilder
    private var chartView: some View {
        switch chart {
        case .overview:
            EmptyView()
        case .cpu:
            percentChart(snapshot.cpuSeries, tint: .green)
        case .memory:
            percentChart(snapshot.memSeries, tint: .blue)
        case .disk:
            percentChart(snapshot.diskTrend, tint: .orange)
        case .network:
            if snapshot.netRxSeries.isEmpty && snapshot.netTxSeries.isEmpty {
                NoHistoryHint()
            } else {
                NetChart(rx: snapshot.netRxSeries, tx: snapshot.netTxSeries)
            }
        }
    }

    @ViewBuilder
    private func percentChart(_ series: [Double], tint: Color) -> some View {
        if series.isEmpty {
            NoHistoryHint()
        } else {
            PercentChart(values: series, tint: tint)
        }
    }
}

/// An agent that has only just started has no history, which is not an error
/// and must not be drawn as a flat line at zero.
private struct NoHistoryHint: View {
    var body: some View {
        Text("No history yet")
            .font(.system(size: 11, design: .monospaced))
            .foregroundStyle(.secondary)
            .frame(
                maxWidth: .infinity,
                minHeight: 44,
                maxHeight: .infinity,
                alignment: .center
            )
    }
}

private struct RefreshButton: View {
    let reload: () async -> Void

    var body: some View {
        Button {
            Task { await reload() }
        } label: {
            Image(systemName: "arrow.clockwise")
        }
        .buttonStyle(.plain)
    }
}

// MARK: - Rendering

/// One line of the overview: an icon, what it is, and one number.
///
/// One number, and not a percentage with the byte counts wedged in beside it.
/// A watch is about a hundred and sixty points wide, and "1.8g / 1.9g" between
/// the label and the percentage had nowhere to go — it came out as `1.8g / 1…`,
/// which is a truncated number rather than a smaller one, and worth less than
/// the space it took. The full figures are on that metric's own page, which is
/// one turn of the crown away and has the width for them.
private struct MetricRow: View {
    let icon: String
    let label: String
    /// Already formatted: a percentage for the three that have one, and the
    /// byte counts for network, which has none.
    let value: String

    /// Nil renders as "--" — a source that cannot measure this must not look
    /// like a server sitting at 0%.
    static func percent(_ value: Double?) -> String {
        value.map { String(format: "%.0f%%", $0) } ?? "--"
    }

    var body: some View {
        HStack(spacing: 5) {
            // Fixed, so the labels start in the same place. The four SF
            // Symbols here are not the same width, and ragged icons make the
            // column of labels look like it was set by hand.
            Image(systemName: icon)
                .font(.system(size: 11))
                .frame(width: 14)
            Text(label)
                .font(.system(size: 11, design: .monospaced))
                .foregroundStyle(.secondary)
            Spacer(minLength: 4)
            // Network's value is twice as long as a percentage, so it shrinks
            // rather than wrapping: a second line here would break the row
            // grid the other three are read against.
            Text(value)
                .font(.system(size: 12, weight: .semibold, design: .monospaced))
                .lineLimit(1)
                .minimumScaleFactor(0.6)
        }
    }
}

private struct PercentChart: View {
    let values: [Double]
    let tint: Color

    var body: some View {
        Chart(Array(values.enumerated()), id: \.offset) { index, value in
            AreaMark(x: .value("t", index), y: .value("%", value))
                .foregroundStyle(tint.opacity(0.25))
            LineMark(x: .value("t", index), y: .value("%", value))
                .foregroundStyle(tint)
        }
        .chartYScale(domain: 0 ... 100)
        .chartXAxis(.hidden)
        .chartYAxis(.hidden)
        // Whatever the page has left. `Chart` expands on its own once nothing
        // pins it, and the minimum is there for the one caller that is inside
        // a scroll view, where "what is left" is unbounded and a flexible view
        // collapses instead.
        .frame(minHeight: 44, maxHeight: .infinity)
    }
}

private struct NetChart: View {
    let rx: [Double]
    let tx: [Double]

    var body: some View {
        Chart {
            ForEach(Array(rx.enumerated()), id: \.offset) { index, value in
                LineMark(x: .value("t", index), y: .value("B/s", value))
                    .foregroundStyle(by: .value("dir", "rx"))
            }
            ForEach(Array(tx.enumerated()), id: \.offset) { index, value in
                LineMark(x: .value("t", index), y: .value("B/s", value))
                    .foregroundStyle(by: .value("dir", "tx"))
            }
        }
        .chartXAxis(.hidden)
        .chartYAxis(.hidden)
        .frame(minHeight: 44, maxHeight: .infinity)
    }
}

// `PreviewProvider` rather than the `#Preview` macro. The macro is available
// now that this target is watchOS 10, but a preview is not worth a diff.
struct ContentView_Previews: PreviewProvider {
    static var previews: some View {
        ContentView()
    }
}
