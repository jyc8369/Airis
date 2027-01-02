import AirisCore
import SwiftUI
import UIKit

/// Path on the docs screen. Back navigation is handled by NavigationStack.
enum DocRoute: Hashable {
    case folder([String])
    case list(String, [String])
    case note(String)
    case graph
}

/// The docs browser. It is the Docs tab, and also a sheet opened from the chat header.
/// `onBack` is set in the sheet (its back button closes the sheet); the tab has no back button.
struct DocsScreen: View {
    @Environment(\.scenePhase) private var phase
    @State private var model: DocsModel
    @State private var path: [DocRoute] = DocsScreen.startPath
    @State private var notice: String?
    let onBack: (() -> Void)?
    let showTabs: Bool

    /// For testing: AIRIS_TEST_DOCS=graph or note:<path> chooses the screen to open (DEBUG builds only).
    static var startPath: [DocRoute] {
        #if DEBUG
        let value = ProcessInfo.processInfo.environment["AIRIS_TEST_DOCS"] ?? ""
        if value == "graph" { return [.graph] }
        if value.hasPrefix("note:") { return [.note(String(value.dropFirst(5)))] }
        if value.hasPrefix("folder:") { return [.folder(value.dropFirst(7).split(separator: "/").map(String.init))] }
        #endif
        return []
    }

    init(config: ServerConfig?, onBack: (() -> Void)? = nil, showTabs: Bool = false) {
        self.onBack = onBack
        self.showTabs = showTabs
        _model = State(initialValue: DocsModel(config: config))
    }

    var body: some View {
        NavigationStack(path: $path) {
            DocsHome(model: model, open: { path.append($0) }, back: onBack)
                .toolbar(.hidden, for: .navigationBar)
                .navigationDestination(for: DocRoute.self) { route in
                    switch route {
                    case .folder(let prefix):
                        DocsFolderView(model: model, prefix: prefix, open: { path.append($0) })
                    case .list(let title, let paths):
                        DocsListView(model: model, title: title, paths: paths, open: { path.append($0) })
                    case .note(let p):
                        DocReaderView(model: model, path: p, open: { path.append($0) }, notice: $notice)
                    case .graph:
                        DocGraphView(model: model, open: { path.append(.note($0)) })
                    }
                }
        }
        .safeAreaInset(edge: .top, spacing: 0) {
            if showTabs {
                HStack { MainTabs(); Spacer() }
                    .padding(.horizontal, 12)
                    .padding(.vertical, 6)
                    .background(Style.background)
            }
        }
        .background(Style.background)
        .task { await model.sync() }
        .onChange(of: phase) { _, new in
            if new == .active { Task { await model.sync() } }
        }
        .alert("Docs", isPresented: Binding(get: { notice != nil }, set: { if !$0 { notice = nil } })) {
            Button("OK") { notice = nil }
        } message: {
            Text(notice ?? "")
        }
    }
}

/// Docs home: last received time and status, shortcuts, folders, graph button.
struct DocsHome: View {
    let model: DocsModel
    let open: (DocRoute) -> Void
    /// Nil in the tab, where there is nothing to go back to.
    let back: (() -> Void)?

    var body: some View {
        let entries = model.entries
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                if let back {
                    Button(action: back) {
                        Image(systemName: "chevron.left").font(.system(size: 19, weight: .semibold)).frame(width: 40, height: 44)
                    }
                    .accessibilityLabel("Back")
                }
                Spacer()
                Button { open(.graph) } label: {
                    Label("Graph", systemImage: "point.3.connected.trianglepath.dotted").font(.callout)
                        .frame(height: 44).padding(.horizontal, 10)
                }
                .disabled(model.notes.isEmpty)
                .accessibilityIdentifier("docs-graph")
            }
            .padding(.horizontal, 8)

            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    Text("Docs").font(.system(.largeTitle, design: .default).weight(.bold))
                    StatusLine(model: model)
                    if !entries.isEmpty {
                        shortcuts(entries)
                        folders(entries)
                    } else if model.status != .unsupported && model.status != .noServer {
                        Text("No docs received.").foregroundStyle(Style.secondary)
                    }
                }
                .padding(.horizontal, 20)
                .padding(.top, 8)
                .padding(.bottom, 24)
            }
            .refreshable { await model.sync() }
        }
        .background(Style.background.ignoresSafeArea())
    }

    @ViewBuilder private func shortcuts(_ entries: [DocEntry]) -> some View {
        let progress = DocsListing.inProgress(entries)
        let plans = DocsListing.plans(entries)
        let hold = model.entry("00 Home/보류.md")
        HStack(spacing: 10) {
            shortcut("In progress", count: progress.count,
                     color: Color(hex: model.shortcutColor(["진행 중"], fallback: "#E0AA1E"))) {
                open(.list("In progress", progress.map(\.path)))
            }
            shortcut("Plans", count: plans.count,
                     color: Color(hex: model.shortcutColor(["계획", "40 Roadmap"], fallback: "#8B6CF6"))) {
                open(.list("Plans", plans.map(\.path)))
            }
            shortcut("On hold", count: hold == nil ? 0 : 1, color: .gray) {
                if let hold { open(.note(hold.path)) }
            }
        }
    }

    private func shortcut(_ title: String, count: Int, color: Color, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            VStack(spacing: 6) {
                HStack(spacing: 6) {
                    Circle().fill(color).frame(width: 8, height: 8)
                    Text(title).font(.callout.weight(.semibold))
                }
                Text("\(count)").font(.caption).foregroundStyle(Style.secondary)
            }
            .frame(maxWidth: .infinity, minHeight: 64)
            .background(Style.surface, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        }
        .buttonStyle(.plain)
    }

    @ViewBuilder private func folders(_ entries: [DocEntry]) -> some View {
        let names = DocsListing.subfolders(entries, in: [])
        Text("Folders").font(.footnote).foregroundStyle(Style.secondary).padding(.top, 6)
        VStack(spacing: 0) {
            ForEach(names, id: \.self) { name in
                Button { open(.folder([name])) } label: {
                    FolderRow(name: name, count: DocsListing.noteCount(entries, in: [name]))
                }
                .buttonStyle(.plain)
                Hairline()
            }
        }
        .background(Style.surface, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
    }
}

/// "Just received · time" or the not-connected banner.
struct StatusLine: View {
    let model: DocsModel

    var body: some View {
        switch model.status {
        case .noServer:
            banner("Set the server address first.", color: Style.secondary)
        case .unsupported:
            banner("The server does not support docs", color: Style.error)
        case .offline(let message):
            VStack(alignment: .leading, spacing: 8) {
                banner("Offline, showing saved docs", color: .orange)
                Text(message).font(.caption).foregroundStyle(Style.secondary)
                if let t = model.fetchedAt { Text("Last received \(stamp(t))").font(.caption).foregroundStyle(Style.secondary) }
            }
        case .syncing:
            Text("Receiving…").font(.subheadline).foregroundStyle(Style.secondary)
        case .idle, .synced:
            if let t = model.fetchedAt {
                HStack(spacing: 6) {
                    Circle().fill(.green).frame(width: 8, height: 8)
                    Text("Just received · \(stamp(t))").font(.subheadline).foregroundStyle(Style.secondary)
                }
            }
        }
    }

    private func banner(_ text: String, color: Color) -> some View {
        Text(text)
            .font(.subheadline.weight(.semibold))
            .foregroundStyle(color)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(12)
            .background(Style.surface, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
    }
}

func stamp(_ date: Date) -> String {
    date.formatted(.dateTime.year().month().day().hour().minute().locale(Locale(identifier: "en_US")))
}

struct FolderRow: View {
    let name: String
    let count: Int

    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: "folder.fill").foregroundStyle(Style.secondary)
            Text(name).foregroundStyle(Style.primary)
            Spacer()
            Text("\(count)").foregroundStyle(Style.secondary).monospacedDigit()
            Image(systemName: "chevron.right").font(.caption).foregroundStyle(Style.muted)
        }
        .padding(.horizontal, 14)
        .frame(minHeight: 52)
        .contentShape(Rectangle())
    }
}

/// Inside a folder: subfolders and notes.
struct DocsFolderView: View {
    let model: DocsModel
    let prefix: [String]
    let open: (DocRoute) -> Void

    var body: some View {
        let entries = model.entries
        let folders = DocsListing.subfolders(entries, in: prefix)
        let notes = DocsListing.notesDirectly(entries, in: prefix)
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                if !folders.isEmpty {
                    VStack(spacing: 0) {
                        ForEach(folders, id: \.self) { name in
                            Button { open(.folder(prefix + [name])) } label: {
                                FolderRow(name: name, count: DocsListing.noteCount(entries, in: prefix + [name]))
                            }
                            .buttonStyle(.plain)
                            Hairline()
                        }
                    }
                    .background(Style.surface, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                }
                NoteList(notes: notes, open: open)
            }
            .padding(20)
        }
        .background(Style.background.ignoresSafeArea())
        .navigationTitle(prefix.last ?? "")
        .navigationBarTitleDisplayMode(.inline)
        .toolbarColorScheme(.dark, for: .navigationBar)
    }
}

/// Shortcut list ("진행 중" in-progress and "계획" plan folders).
struct DocsListView: View {
    let model: DocsModel
    let title: String
    let paths: [String]
    let open: (DocRoute) -> Void

    var body: some View {
        let notes = paths.compactMap(model.entry)
        ScrollView {
            NoteList(notes: notes, open: open).padding(20)
        }
        .background(Style.background.ignoresSafeArea())
        .navigationTitle(title)
        .navigationBarTitleDisplayMode(.inline)
        .toolbarColorScheme(.dark, for: .navigationBar)
    }
}

struct NoteList: View {
    let notes: [DocEntry]
    let open: (DocRoute) -> Void

    var body: some View {
        if notes.isEmpty {
            Text("No docs.").foregroundStyle(Style.secondary)
        } else {
            VStack(spacing: 0) {
                ForEach(notes, id: \.path) { note in
                    Button { open(.note(note.path)) } label: {
                        VStack(alignment: .leading, spacing: 3) {
                            Text(DocPath.noteName(note.path)).foregroundStyle(Style.primary)
                            Text(DocPath.folders(note.path).joined(separator: " / ")).font(.caption).foregroundStyle(Style.secondary)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, 14)
                        .padding(.vertical, 12)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    Hairline()
                }
            }
            .background(Style.surface, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        }
    }
}

/// Reads a document. Hides the frontmatter; [[links]] move between documents (back navigation uses the screen stack).
struct DocReaderView: View {
    @Environment(AppModel.self) private var app
    let model: DocsModel
    let path: String
    let open: (DocRoute) -> Void
    @Binding var notice: String?

    var body: some View {
        let source = model.body(path) ?? ""
        let text = DocFrontmatter.split(source).body
        let entry = model.entry(path)
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                Text(DocPath.folders(path).joined(separator: " / ") + (entry.map { " · \(stamp(Date(timeIntervalSince1970: TimeInterval($0.modified))))" } ?? ""))
                    .font(.caption).foregroundStyle(Style.secondary)
                if model.body(path) == nil {
                    Text("This doc is not in the saved copy.").foregroundStyle(Style.error)
                }
                DocBlocks(model: model, blocks: parseDocMarkdown(text), open: open, notice: $notice)
            }
            .padding(20)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .background(Style.background.ignoresSafeArea())
        .navigationTitle(DocPath.noteName(path))
        .navigationBarTitleDisplayMode(.inline)
        .toolbarColorScheme(.dark, for: .navigationBar)
        // A passage goes to the chat that is open, if any.
        .environment(\.addQuote, app.path.last.map { id in
            { text in app.addQuote(id, ChatQuote(text: text, source: DocPath.noteName(path))) }
        })
        .environment(\.openURL, OpenURLAction { url in
            if url.scheme == "airis-wiki" {
                let raw = String(url.absoluteString.dropFirst("airis-wiki:".count))
                let name = raw.removingPercentEncoding ?? raw
                if let target = model.note(named: name) {
                    open(.note(target.path))
                } else {
                    notice = "Doc ‘\(name)’ not found."
                }
                return .handled
            }
            return .systemAction
        })
    }
}

struct DocBlocks: View {
    let model: DocsModel
    let blocks: [DocBlock]
    let open: (DocRoute) -> Void
    @Binding var notice: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            ForEach(Array(blocks.enumerated()), id: \.offset) { _, block in
                view(block)
            }
        }
        .font(.callout)
        .foregroundStyle(Style.bodyText)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    @ViewBuilder private func view(_ block: DocBlock) -> some View {
        switch block {
        case .heading(let level, let text):
            Text(inline(text))
                .font(level <= 1 ? .title.weight(.bold) : level == 2 ? .title2.weight(.bold) : .title3.weight(.bold))
                .foregroundStyle(Style.emphasis)
                .padding(.top, level <= 2 ? 8 : 2)
        case .paragraph(let text):
            SelectableText(text: richText(text))
        case .item(let marker, let depth, let text):
            HStack(alignment: .top, spacing: 8) {
                Text(marker).foregroundStyle(Style.secondary).monospacedDigit()
                SelectableText(text: richText(text))
            }
            .padding(.leading, CGFloat(depth) * 18)
        case .quote(let text):
            SelectableText(text: richText(text, color: Style.secondary, lineSpacing: 0))
                .padding(.leading, 12)
                .overlay(alignment: .leading) { Rectangle().fill(Style.muted).frame(width: 3) }
        case .code(let language, let code) where language.lowercased() == "mermaid":
            MermaidView(source: code)
        case .code(let language, let code):
            VStack(alignment: .leading, spacing: 6) {
                Text(language.isEmpty ? "Code" : language).font(.caption).foregroundStyle(Style.secondary).fontDesign(.monospaced)
                ScrollView(.horizontal) {
                    SelectableText(text: codeText(code)).fixedSize()
                }
            }
            .padding(12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Style.surface, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        case .table(let header, let rows):
            ScrollView(.horizontal) {
                Grid(alignment: .leading, horizontalSpacing: 16, verticalSpacing: 8) {
                    GridRow {
                        ForEach(Array(header.enumerated()), id: \.offset) { _, c in
                            Text(inline(c)).font(.callout.weight(.bold)).foregroundStyle(Style.emphasis)
                        }
                    }
                    Divider().gridCellUnsizedAxes(.horizontal)
                    ForEach(Array(rows.enumerated()), id: \.offset) { _, row in
                        GridRow {
                            ForEach(Array(row.enumerated()), id: \.offset) { _, c in
                                Text(inline(c))
                            }
                        }
                    }
                }
            }
        case .rule:
            Hairline()
        case .image(let ref):
            DocImage(model: model, ref: ref)
        }
    }
}

/// Image insert. Draws only files present in the saved copy. If missing, writes the name.
struct DocImage: View {
    let model: DocsModel
    let ref: DocImageRef
    @State private var zoomed: URL?

    var body: some View {
        if let url = model.imageURL(named: ref.name), let image = UIImage(contentsOfFile: url.path) {
            Image(uiImage: image)
                .resizable()
                .scaledToFit()
                .frame(maxWidth: ref.width.map { CGFloat($0) } ?? .infinity)
                .accessibilityLabel(ref.name)
                .accessibilityAddTraits(.isButton)
                .onTapGesture { zoomed = url }
                .fileViewer($zoomed)
        } else {
            Text("Image not found: \(ref.name)").font(.caption).foregroundStyle(Style.muted)
        }
    }
}
