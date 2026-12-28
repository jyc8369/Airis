import AirisCore
import SwiftUI

/// Engine, model and effort choice, for new conversations and engine switching.
/// A nil model or effort means the default: nothing is sent.
struct EngineSheet: View {
    let title: String
    let confirm: String
    let onConfirm: (Engine, String?, String?) -> Void

    @Environment(AppModel.self) private var app
    @Environment(\.dismiss) private var dismiss
    @State private var engine: Engine
    @State private var model: String?
    @State private var effort: String?

    init(title: String, confirm: String, engine: Engine, model: String? = nil, effort: String? = nil,
         onConfirm: @escaping (Engine, String?, String?) -> Void) {
        self.title = title
        self.confirm = confirm
        self.onConfirm = onConfirm
        // Starts from the current choice, so confirming unchanged does not reset it.
        _engine = State(initialValue: engine)
        _model = State(initialValue: model)
        _effort = State(initialValue: effort)
    }

    var body: some View {
        let options = app.session.models[engine] ?? []
        let chosen = options.first { $0.id == model }

        ScrollView {
            VStack(alignment: .leading, spacing: 10) {
                Text(title).font(.title3.weight(.semibold)).padding(.bottom, 4)
                ForEach(Engine.allCases) { item in
                    Button {
                        if item != engine {
                            engine = item
                            model = nil
                            effort = nil
                        }
                    } label: {
                        HStack(spacing: 12) {
                            EngineDot(engine: item)
                            Text(item.label)
                            Spacer()
                            if item == engine { Image(systemName: "checkmark") }
                        }
                        .padding(16)
                        .background(item == engine ? Style.bubble : Style.surface,
                                    in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("engine-\(item.rawValue)")
                }
                row("모델", value: chosen?.label ?? model, id: "model", options: options.map { ($0.id, $0.label) }) { id in
                    model = id
                    if let effort, !(options.first { $0.id == id }?.efforts.contains(effort) ?? false) {
                        self.effort = nil
                    }
                }
                row("추론 강도", value: effort, id: "effort", options: (chosen?.efforts ?? []).map { ($0, $0) }) { effort = $0 }
                Button(confirm) {
                    onConfirm(engine, model, effort)
                    dismiss()
                }
                .buttonStyle(PrimaryButtonStyle())
                .accessibilityIdentifier("engine-confirm")
                .padding(.top, 6)
            }
            .foregroundStyle(Style.primary)
            .padding(20)
        }
        .presentationDetents([.large])
        .presentationDragIndicator(.visible)
        .presentationBackground(Color(white: 0.08))
    }

    /// A row that opens a list; the first choice is always the default.
    private func row(_ label: String, value: String?, id: String, options: [(String, String)],
                     pick: @escaping (String?) -> Void) -> some View {
        Menu {
            Button("기본값") { pick(nil) }
            ForEach(options, id: \.0) { option in
                Button(option.1) { pick(option.0) }
            }
        } label: {
            HStack {
                Text(label).foregroundStyle(Style.secondary)
                Spacer()
                Text(value ?? "기본값").lineLimit(1)
                Image(systemName: "chevron.up.chevron.down").font(.caption).foregroundStyle(Style.muted)
            }
            .padding(16)
            .background(Style.surface, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        }
        .accessibilityIdentifier("pick-\(id)")
    }
}
