import Foundation

extension Transfer {
    var isOver: Bool { [.completed, .failed, .cancelled].contains(status) }
    /// Not counting transfers that wait for an absent device.
    var isRunning: Bool { !isOver && status != .queued }

    /// Between 0 and 1, or nil while nobody knows.
    var progress: Double? {
        guard status == .transferring || status == .finishing else { return nil }
        if bytesTotal > 0 { return min(1, Double(bytesDone) / Double(bytesTotal)) }
        return entriesTotal > 0 ? min(1, Double(entriesDone) / Double(entriesTotal)) : nil
    }

    var content: String {
        if kind == .text { return Words.transferMessage }
        guard let first = items.first else { return Words.items(count: entriesTotal) }
        return items.count == 1 ? first : Words.itemsMore(count: items.count - 1, name: first)
    }

    var peer: String {
        direction == .send ? Words.transferTo(name: peerName) : Words.transferFrom(name: peerName)
    }

    var statusWords: String {
        switch status {
        case .queued: Words.statusQueued
        case .connecting: Words.statusConnecting
        case .waiting: Words.statusWaiting
        case .transferring: direction == .send ? Words.statusSending : Words.statusReceiving
        case .finishing: Words.statusFinishing
        case .completed: direction == .send ? Words.statusSent : Words.statusReceived
        case .failed: Words.statusFailed
        case .cancelled: Words.statusCancelled
        }
    }

    /// Like “12 MB of 80 MB · 9 MB/s · 7 seconds left”.
    var progressWords: String {
        guard status == .transferring else { return bytesTotal > 0 ? bytesTotal.asSize : "" }
        var parts = [Words.transferProgress(done: bytesDone.asSize, total: bytesTotal.asSize)]
        if bytesPerSec > 0 {
            parts.append(Words.transferRate(size: bytesPerSec.asSize))
            let seconds = Int((bytesTotal - bytesDone) / bytesPerSec)
            parts.append(
                seconds < 60 ? Words.transferSecondsLeft(count: max(1, seconds))
                    : seconds < 3600 ? Words.transferMinutesLeft(count: seconds / 60)
                    : Words.transferHoursLeft(count: seconds / 3600))
        }
        return parts.asFacts
    }
}

extension Int64 {
    /// Never split between two lines.
    var asSize: String { formatted(.byteCount(style: .file)).replacing(" ", with: "\u{a0}") }
}
