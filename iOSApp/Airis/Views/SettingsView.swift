import AirisCore
import SwiftUI

struct SettingsView: View {
    /// Nil when there is nothing to go back to yet.
    let onClose: (() -> Void)?

    @Environment(AppModel.self) private var model
    @State private var address = ""
    @State private var hasSaved = false
    @State private var message: (text: String, good: Bool)?
    @State private var testing = false
    @State private var confirmingClear = false

    var body: some View {
        VStack(spacing: 0) {
            TitleBar(title: "Settings", subtitle: model.session.link.message, onBack: onClose) { EmptyView() }
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    Text("Server address").font(.footnote.weight(.semibold)).foregroundStyle(Style.secondary)
                    TextField("", text: $address, prompt: Text(verbatim: ServerAddress.example))
                        .keyboardType(.URL)
                        .textContentType(.URL)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .field()
                        .accessibilityIdentifier("server-address")
                    if let message {
                        Text(message.text)
                            .font(.callout)
                            .foregroundStyle(message.good ? .green : Style.error)
                            .accessibilityIdentifier("settings-message")
                    }
                    Text("http is allowed only for Tailscale IP addresses (100.64.0.0/10). Other addresses require https. Tailscale must be running on the phone.")
                        .font(.footnote)
                        .foregroundStyle(Style.secondary)
                    Text(pushStatusLine(Push.shared.state))
                        .font(.footnote)
                        .foregroundStyle(Style.secondary)
                        .accessibilityIdentifier("push-status")
                    Button("Save and connect", action: save)
                        .buttonStyle(PrimaryButtonStyle())
                        .accessibilityIdentifier("save")
                    Button(action: test) {
                        HStack(spacing: 8) {
                            if testing { ProgressView().controlSize(.small) }
                            Text("Test connection")
                        }
                        .frame(maxWidth: .infinity)
                        .padding(.vertical, 13)
                        .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).stroke(Style.separator))
                    }
                    .disabled(testing)
                    .accessibilityIdentifier("test")
                    if hasSaved {
                        Button("Clear saved connection", role: .destructive) { confirmingClear = true }
                            .frame(maxWidth: .infinity)
                            .padding(.vertical, 10)
                            .foregroundStyle(Style.error)
                            .accessibilityIdentifier("clear")
                    }
                }
                .padding(24)
            }
            .scrollDismissesKeyboard(.interactively)
        }
        .foregroundStyle(Style.primary)
        .background(Style.background.ignoresSafeArea())
        .onAppear {
            address = model.settings.address
            hasSaved = !model.settings.address.isEmpty
        }
        .onChange(of: address) { message = nil }
        .alert("Clear the saved address?", isPresented: $confirmingClear) {
            Button("Clear", role: .destructive) {
                model.settings.clear()
                onClose?()
                model.connect()
            }
            Button("Cancel", role: .cancel) {}
        }
    }

    /// The address to use, or nil after showing why not.
    private func input() -> URL? {
        switch ServerAddress.parse(address) {
        case .failure(let rejected):
            message = (rejected.reason, false)
            return nil
        case .success(let url):
            return url
        }
    }

    private func save() {
        guard let url = input() else { return }
        model.settings.save(address: url.absoluteString)
        Notifications.ask()
        onClose?()
        model.connect()
    }

    private func test() {
        guard let url = input() else { return }
        let client = RelayClient(ServerConfig(baseURL: url))
        testing = true
        message = nil
        Task {
            do {
                // Health and the list are both read: together they tell a wrong address from a refused one.
                let version = try await client.health().version ?? "unknown"
                _ = try await client.list()
                message = ("Connected. Server version \(version)", true)
            } catch {
                message = (describe(error), false)
            }
            testing = false
        }
    }
}

private extension View {
    func field() -> some View {
        padding(14)
            .background(Style.surface, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).stroke(Style.separator, lineWidth: 0.5))
    }
}
