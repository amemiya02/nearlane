import WidgetKit
import SwiftUI
import ActivityKit

@main
struct NearlaneWidgetBundle: WidgetBundle {
    var body: some Widget {
        NearlaneTransferLiveActivity()
    }
}

struct NearlaneTransferLiveActivity: Widget {
    var body: some WidgetConfiguration {
        ActivityConfiguration(for: NearlaneTransferAttributes.self) { context in
            // Lock Screen / Banner Live Activity UI (§4.2)
            VStack(alignment: .leading, spacing: 6) {
                HStack {
                    Image(systemName: "paperplane.fill")
                    Text(context.attributes.peerName).font(.headline)
                    Spacer()
                    Text("\(context.state.itemsCompleted)/\(context.state.totalItems)")
                        .font(.caption.monospacedDigit())
                }
                let progress = context.state.totalBytes > 0
                    ? Double(context.state.bytesTransferred) / Double(context.state.totalBytes)
                    : 0
                ProgressView(value: min(max(progress, 0), 1))
            }
            .padding()
        } dynamicIsland: { context in
            DynamicIsland {
                DynamicIslandExpandedRegion(.leading) {
                    Image(systemName: "paperplane.circle.fill")
                }
                DynamicIslandExpandedRegion(.trailing) {
                    Text("\(context.state.itemsCompleted)/\(context.state.totalItems)")
                        .font(.caption.monospacedDigit())
                }
                DynamicIslandExpandedRegion(.bottom) {
                    let progress = context.state.totalBytes > 0
                        ? Double(context.state.bytesTransferred) / Double(context.state.totalBytes)
                        : 0
                    ProgressView(value: min(max(progress, 0), 1))
                }
            } compactLeading: {
                Image(systemName: "paperplane.fill")
            } compactTrailing: {
                let pct = context.state.totalBytes > 0
                    ? Int((Double(context.state.bytesTransferred) / Double(context.state.totalBytes)) * 100)
                    : 0
                Text("\(pct)%").font(.caption2.monospacedDigit())
            } minimal: {
                Image(systemName: "paperplane.fill")
            }
        }
    }
}
