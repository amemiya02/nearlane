import SwiftUI

extension View {
    /// Asks before a device loses its trust, on all of the user's devices.
    func removalDialog(_ device: Binding<Device?>, model: AppModel) -> some View {
        confirmationDialog(
            device.wrappedValue.map { Words.deviceRemoveTitle(name: $0.name) } ?? "",
            isPresented: Binding { device.wrappedValue != nil } set: { if !$0 { device.wrappedValue = nil } },
            titleVisibility: .visible,
            presenting: device.wrappedValue
        ) { device in
            Button(Words.actionRemove, role: .destructive) { model.perform("remove_device", ["id": device.id]) }
            Button(Words.actionCancel, role: .cancel) {}
        } message: { _ in
            Text(Words.deviceRemoveBody)
        }
    }

    /// Says why something the user asked for did not work. A sheet needs this too, because nothing
    /// that it covers can show an alert.
    func failureAlert(_ failure: Binding<EngineError?>, isCovered: Bool = false) -> some View {
        alert(
            failure.wrappedValue?.words ?? "",
            isPresented: Binding { failure.wrappedValue != nil && !isCovered } set: { if !$0 { failure.wrappedValue = nil } }
        ) {
            Button(Words.actionClose, role: .cancel) {}
        }
    }
}
