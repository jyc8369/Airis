import AirisCore
import SwiftUI

struct SettingsView: View {
    /// Nil when there is nothing to go back to yet.
    let onClose: (() -> Void)?

    @Environment(AppModel.self) private var model
    @State private var address = ""
    @State private var token = ""
    @State private var hasToken = false
    @State private var message: (text: String, good: Bool)?
    @State private var testing = false
    @State private var confirmingClear = false

    var body: some View {
        VStack(spacing: 0) {
            TitleBar(title: "설정", subtitle: model.session.link.message, onBack: onClose) { EmptyView() }
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    Text("서버 주소").font(.footnote.weight(.semibold)).foregroundStyle(Style.secondary)
                    TextField("", text: $address, prompt: Text(verbatim: ServerAddress.example))
                        .keyboardType(.URL)
                        .textContentType(.URL)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .field()
                        .accessibilityIdentifier("server-address")
                    Text("토큰").font(.footnote.weight(.semibold)).foregroundStyle(Style.secondary)
                    SecureField("", text: $token, prompt: Text(hasToken ? "저장됨 · 바꿀 때만 입력" : "토큰"))
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .field()
                        .accessibilityIdentifier("token")
                    if let message {
                        Text(message.text)
                            .font(.callout)
                            .foregroundStyle(message.good ? .green : Style.error)
                            .accessibilityIdentifier("settings-message")
                    }
                    Text("http는 Tailscale IP 주소(100.64.0.0/10)에만 허용됩니다. 그 밖의 주소는 https가 필요합니다. 휴대전화의 Tailscale이 켜져 있어야 합니다.")
                        .font(.footnote)
                        .foregroundStyle(Style.secondary)
                    Button("저장하고 연결", action: save)
                        .buttonStyle(PrimaryButtonStyle())
                        .accessibilityIdentifier("save")
                    Button(action: test) {
                        HStack(spacing: 8) {
                            if testing { ProgressView().controlSize(.small) }
                            Text("연결 시험")
                        }
                        .frame(maxWidth: .infinity)
                        .padding(.vertical, 13)
                        .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).stroke(Style.separator))
                    }
                    .disabled(testing)
                    .accessibilityIdentifier("test")
                    if hasToken {
                        Button("저장한 연결 정보 지우기", role: .destructive) { confirmingClear = true }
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
            hasToken = model.settings.token != nil
        }
        .onChange(of: address) { message = nil }
        .onChange(of: token) { message = nil }
        .alert("저장한 주소와 토큰을 지울까요?", isPresented: $confirmingClear) {
            Button("지우기", role: .destructive) {
                model.settings.clear()
                onClose?()
                model.connect()
            }
            Button("취소", role: .cancel) {}
        }
    }

    /// The address and token to use, or nil after showing why not.
    private func input() -> (address: String, token: String)? {
        switch ServerAddress.parse(address) {
        case .failure(let rejected):
            message = (rejected.reason, false)
        case .success(let url):
            let typed = token.trimmingCharacters(in: .whitespacesAndNewlines)
            var saved: URL?
            if case .success(let old) = ServerAddress.parse(model.settings.address) { saved = old }
            if !typed.isEmpty {
                if ServerConfig.isValidToken(typed) { return (url.absoluteString, typed) }
                message = ("토큰에 쓸 수 없는 문자가 있습니다.", false)
            } else if let stored = model.settings.token, url == saved {
                return (url.absoluteString, stored)
            } else {
                // A stored token is never sent to a different server without being typed again.
                message = ("토큰을 입력하세요.", false)
            }
        }
        return nil
    }

    private func save() {
        guard let input = input() else { return }
        guard model.settings.save(input) else {
            message = ("토큰을 키체인에 저장하지 못했습니다.", false)
            return
        }
        token = ""
        Notifications.ask()
        onClose?()
        model.connect()
    }

    private func test() {
        guard let input = input(), let url = URL(string: input.address) else { return }
        let client = RelayClient(ServerConfig(baseURL: url, token: input.token))
        testing = true
        message = nil
        Task {
            do {
                // Health needs no token and the list does: together they tell the two apart.
                let version = try await client.health()
                _ = try await client.list()
                message = ("연결되었습니다. 서버 버전 \(version)", true)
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
