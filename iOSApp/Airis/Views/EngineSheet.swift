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
    /// The engine the sheet opened with. It stays listed even when the server no longer offers it, so an existing chat can still show its choice.
    private let initial: Engine
    @State private var engine: Engine
    @State private var model: String?
    @State private var effort: String?

    init(title: String, confirm: String, engine: Engine, model: String? = nil, effort: String? = nil,
         onConfirm: @escaping (Engine, String?, String?) -> Void) {
        self.title = title
        self.confirm = confirm
        self.onConfirm = onConfirm
        // Starts from the current choice, so confirming unchanged does not reset it.
        self.initial = engine
        _engine = State(initialValue: engine)
        _model = State(initialValue: model)
        _effort = State(initialValue: effort)
    }

    var body: some View {
        let options = app.session.models[engine] ?? []
        let chosen = options.first { $0.id == model }
        let offered = offeredEngines(app.session.models)
        let efforts = chosen?.efforts ?? []

        ScrollView {
            VStack(alignment: .leading, spacing: 6) {
                Text(title).font(.title3.weight(.semibold)).padding(.bottom, 8)

                section("Engine") {
                    ForEach(Engine.allCases.filter { offered.contains($0) || $0 == initial }) { item in
                        choice(item.label, selected: item == engine, id: "engine-\(item.rawValue)",
                               leading: { EngineDot(engine: item) }) {
                            if item != engine {
                                engine = item
                                model = nil
                                effort = nil
                            }
                        }
                    }
                }

                section("Model") {
                    choice("Default", selected: model == nil, id: "model-default", leading: { EmptyView() }) {
                        selectModel(nil, options: options)
                    }
                    ForEach(options) { option in
                        choice(option.label, selected: option.id == model, id: "model-\(option.id)", leading: { EmptyView() }) {
                            selectModel(option.id, options: options)
                        }
                    }
                }

                if !efforts.isEmpty {
                    section("Effort") {
                        choice("Default", selected: effort == nil, id: "effort-default", leading: { EmptyView() }) {
                            effort = nil
                        }
                        ForEach(efforts, id: \.self) { value in
                            choice(value, selected: value == effort, id: "effort-\(value)", leading: { EmptyView() }) {
                                effort = value
                            }
                        }
                    }
                }

                Button(confirm) {
                    onConfirm(engine, model, effort)
                    dismiss()
                }
                .buttonStyle(PrimaryButtonStyle())
                .accessibilityIdentifier("engine-confirm")
                .padding(.top, 14)
            }
            .foregroundStyle(Style.primary)
            .padding(20)
        }
        .presentationDetents([.large])
        .presentationDragIndicator(.visible)
        .presentationBackground(Color(white: 0.135))
    }

    private func selectModel(_ id: String?, options: [ModelOption]) {
        model = id
        // An effort the new model does not accept is dropped.
        if let effort, !(options.first { $0.id == id }?.efforts.contains(effort) ?? false) {
            self.effort = nil
        }
    }

    private func section<Content: View>(_ name: String, @ViewBuilder content: () -> Content) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(name)
                .font(.footnote.weight(.semibold))
                .foregroundStyle(Style.secondary)
                .padding(.top, 10)
            content()
        }
    }

    /// One row of a list: the checkmark marks the current choice.
    private func choice<Leading: View>(_ label: String, selected: Bool, id: String,
                                       @ViewBuilder leading: () -> Leading,
                                       action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 12) {
                leading()
                Text(label).lineLimit(1)
                Spacer(minLength: 8)
                if selected {
                    Image(systemName: "checkmark")
                        .font(.body.weight(.semibold))
                }
            }
            .padding(16)
            .background(selected ? Style.bubble : Style.surface,
                        in: RoundedRectangle(cornerRadius: 14, style: .continuous))
            .contentShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
        .accessibilityAddTraits(selected ? .isSelected : [])
        .accessibilityIdentifier(id)
    }
}
