//
//  WatchStatusWidget.swift
//  WatchStatusWidget Extension
//
//  Complications for the server the watch app was last showing. Everything is
//  read from the App Group the app writes after each successful refresh — a
//  widget extension gets a few seconds of runtime and no credentials, so it
//  never fetches anything itself.
//

import Charts
import SwiftUI
import WidgetKit

struct WatchProvider: TimelineProvider {
    func placeholder(in context: Context) -> WatchEntry {
        WatchEntry(
            date: Date(),
            snapshot: .placeholder(name: "Server"),
            chart: .cpu,
            configured: true,
            old: false
        )
    }

    func getSnapshot(in context: Context, completion: @escaping (WatchEntry) -> Void) {
        completion(loadEntry(at: Date()))
    }

    func getTimeline(in context: Context, completion: @escaping (Timeline<WatchEntry>) -> Void) {
        // The app reloads these timelines as soon as it has fresher data
        // (`ComplicationRefresh`, or whoever opens it). Nothing here can read a
        // server, so without that the reading only gets older, and a second
        // entry flips it to `old` on time without waking the extension on a
        // polling timer that would burn watchOS complication reload budget.
        let now = Date()
        let (entry, stored) = loadEntryWithStored(at: now)
        var entries = [entry]
        if let stored, let turnsOldDate = ReadingAge.turnsOld(stored.updatedAt, after: now) {
            entries.append(
                WatchEntry(
                    date: turnsOldDate,
                    snapshot: stored,
                    chart: entry.chart,
                    configured: true,
                    old: true
                )
            )
        }
        completion(Timeline(entries: entries, policy: .never))
    }

    private func loadEntry(at date: Date) -> WatchEntry {
        loadEntryWithStored(at: date).0
    }

    private func loadEntryWithStored(at date: Date) -> (WatchEntry, WatchSnapshot?) {
        // By id, with a fallback to the first — see `WatchStore.selectedServer`.
        guard let server = WatchStore.selectedServer() else {
            return (
                WatchEntry(
                    date: date,
                    snapshot: .placeholder(name: "-"),
                    chart: .overview,
                    configured: false,
                    old: false
                ),
                nil
            )
        }
        let stored = WatchStore.snapshot(id: server.id)
        return (
            WatchEntry(
                date: date,
                // No reading yet means the app has not managed to load this server
                // since it was configured; the name is still worth showing.
                snapshot: stored ?? .placeholder(name: server.name),
                // Both axes of the app's navigation, so the complication is a
                // shortcut back to what was last being looked at rather than a
                // fixed view of CPU.
                chart: WatchStore.selectedChart,
                configured: true,
                old: stored.map { ReadingAge.isOld($0.updatedAt, at: date) } ?? false
            ),
            stored
        )
    }
}

struct WatchEntry: TimelineEntry {
    let date: Date
    let snapshot: WatchSnapshot
    let chart: WatchChart
    let configured: Bool
    /// See `ReadingAge`.
    let old: Bool
}

struct WatchStatusWidgetEntryView: View {
    var entry: WatchProvider.Entry

    @Environment(\.widgetFamily) var family

    /// Which metric this complication is about, and everything drawn from it.
    ///
    /// Follows the app's own chart selection, with one exception: the overview
    /// page has no single number, and a complication has room for exactly one.
    /// CPU stands in for it — the reading someone glances at a watch face for.
    private var metric: (label: String, icon: String, percent: Double?, detail: String?, series: [Double]) {
        switch entry.chart {
        case .memory:
            return ("Mem", "memorychip", entry.snapshot.mem, entry.snapshot.memText, entry.snapshot.memSeries)
        case .disk:
            return ("Disk", "externaldrive", entry.snapshot.disk, entry.snapshot.diskText, entry.snapshot.diskTrend)
        case .network:
            // A rate, not a percentage: there is no ceiling to show it against,
            // so the gauge stays empty and the text carries the reading.
            return ("Net", "network", nil, entry.snapshot.netText, entry.snapshot.netRxSeries)
        case .overview, .cpu:
            // Optional, and nil here rather than the memory text it used to
            // borrow: a percentage of one core count has no second number to
            // put beside it, and printing "1.3g / 1.9g" under a CPU heading
            // says something that is not true of CPU. Uptime is the one thing
            // worth the line when there is no chart to fill it.
            return ("CPU", "cpu", entry.snapshot.cpu, entry.snapshot.uptime, entry.snapshot.cpuSeries)
        }
    }

    /// In place of the metric's own, or beside the reading, once it is old.
    private var oldIcon: String { "exclamationmark.triangle" }

    private var valueText: String {
        metric.percent.map { String(format: "%.0f%%", $0) } ?? "--"
    }

    var body: some View {
        let metric = self.metric
        switch family {
        case .accessoryCircular:
            Gauge(value: metric.percent ?? 0, in: 0 ... 100) {
                Image(systemName: entry.old ? oldIcon : metric.icon)
            } currentValueLabel: {
                Text(metric.percent.map { String(format: "%.0f", $0) } ?? "--")
                    .font(.system(size: 12, weight: .bold, design: .monospaced))
            }
            .gaugeStyle(.accessoryCircular)
        case .accessoryRectangular:
            VStack(alignment: .leading, spacing: 1) {
                HStack(spacing: 4) {
                    Text(entry.snapshot.name)
                        .font(.system(size: 12, weight: .semibold, design: .monospaced))
                        .lineLimit(1)
                    Spacer(minLength: 0)
                    Text(metric.percent == nil ? metric.label : valueText)
                        .font(.system(size: 12, design: .monospaced))
                }
                if entry.old {
                    Label {
                        Text(entry.snapshot.updatedAt, style: .relative)
                    } icon: {
                        Image(systemName: oldIcon)
                    }
                    .font(.system(size: 11, design: .monospaced))
                    .lineLimit(1)
                } else if metric.series.isEmpty, let detail = metric.detail, !detail.isEmpty {
                    Text(detail)
                        .font(.system(size: 11, design: .monospaced))
                        .lineLimit(1)
                } else if !metric.series.isEmpty {
                    TrendLine(values: metric.series, isPercent: metric.percent != nil)
                }
            }
        case .accessoryInline:
            // The label when there is neither a percentage nor a detail, so
            // the line still says which reading it is about.
            let line = "\(entry.snapshot.name) \(metric.percent == nil ? (metric.detail ?? metric.label) : valueText)"
            if entry.old {
                Label(line, systemImage: oldIcon)
            } else {
                Text(line)
            }
        default:
            VStack {
                Text(entry.snapshot.name).lineLimit(1)
                Text(valueText)
            }
        }
    }
}

/// One series, scaled by what it measures.
///
/// A percentage is drawn against a fixed 0...100 so two glances at the same
/// complication are comparable; a byte rate has no ceiling to draw against, and
/// pinning one to 0...100 would flatten every line above 100 B/s against the
/// top of the box. The two need different scales, and `chartYScale` takes a
/// domain whose type differs between them — hence a branch on the view rather
/// than on the argument.
private struct TrendLine: View {
    let values: [Double]
    let isPercent: Bool

    var body: some View {
        if isPercent {
            chart.chartYScale(domain: 0 ... 100)
        } else {
            chart
        }
    }

    private var chart: some View {
        Chart(Array(values.enumerated()), id: \.offset) { index, value in
            AreaMark(x: .value("t", index), y: .value("v", value))
                .foregroundStyle(.tertiary)
            LineMark(x: .value("t", index), y: .value("v", value))
        }
        .chartXAxis(.hidden)
        .chartYAxis(.hidden)
    }
}

struct WatchStatusWidget: Widget {
    let kind: String = "WatchStatusWidget"

    var body: some WidgetConfiguration {
        StaticConfiguration(kind: kind, provider: WatchProvider()) { entry in
            WatchStatusWidgetEntryView(entry: entry)
        }
        .configurationDisplayName("Server Status")
        .description("Shows the server the watch app was last on.")
        .supportedFamilies([.accessoryCircular, .accessoryRectangular, .accessoryInline])
    }
}

// `PreviewProvider` rather than the `#Preview` macro. The macro is available
// now that this target is watchOS 10, but a preview is not worth a diff.
struct WatchStatusWidget_Previews: PreviewProvider {
    static var previews: some View {
        WatchStatusWidgetEntryView(
            entry: WatchEntry(
                date: Date(),
                snapshot: WatchSnapshot(
                    serverId: "demo",
                    name: "Server",
                    updatedAt: Date(),
                    cpu: 37,
                    mem: 68,
                    disk: 24,
                    memText: "1.3g / 1.9g",
                    diskText: "7.1g / 30g",
                    netText: "712k / 1.2m",
                    uptime: "up 3 days",
                    cpuSeries: [12, 30, 22, 48, 37, 41, 35],
                    memSeries: [60, 62, 65, 68],
                    netRxSeries: [],
                    netTxSeries: [],
                    diskSeries: [24, 24, 25, 24]
                ),
                chart: .cpu,
                configured: true,
                old: false
            )
        )
        .previewContext(WidgetPreviewContext(family: .accessoryRectangular))
    }
}
