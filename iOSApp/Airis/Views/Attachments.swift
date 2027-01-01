import AirisCore
import QuickLookThumbnailing
import SwiftUI
import UIKit

/// Size text such as "1.2 MB", in the device language.
func byteText(_ bytes: Int64) -> String {
    ByteCountFormatter.string(fromByteCount: bytes, countStyle: .file)
}

/// One attachment. Images are drawn as pictures and PDFs as their first page in the input bar;
/// everything else, and PDFs in a bubble, is a card with the file type, name and size.
/// Tapping opens QuickLook through `onOpen`. `fileURL` is nil while the local copy is not there yet.
struct AttachmentTile: View {
    enum Layout { case thumb, bubble }

    let name: String
    let size: Int64
    let fileURL: URL?
    var layout: Layout = .thumb
    var onRemove: (() -> Void)?
    var onOpen: () -> Void = {}

    @State private var picture: UIImage?

    private var kind: AttachmentKind { attachmentKind(name) }
    private var side: CGFloat { layout == .thumb ? 64 : 220 }
    private var showsPicture: Bool { kind == .image || (kind == .pdf && layout == .thumb) }

    var body: some View {
        // Not a Button: a Button would merge its picture into one element and hide the identifier.
        content
        .contentShape(Rectangle())
        .onTapGesture(perform: onOpen)
        .accessibilityAddTraits(.isButton)
        .overlay(alignment: .topTrailing) {
            if let onRemove {
                Button(action: onRemove) {
                    Image(systemName: "xmark")
                        .font(.system(size: 10, weight: .bold))
                        .foregroundStyle(.white)
                        .frame(width: 22, height: 22)
                        .background(Color.black.opacity(0.75), in: Circle())
                }
                .offset(x: 6, y: -6)
                .accessibilityLabel("Remove attachment: \(name)")
                .accessibilityIdentifier("attachment-remove")
            }
        }
        .task(id: fileURL) { await loadPicture() }
    }

    @ViewBuilder private var content: some View {
        if showsPicture, let picture {
            // A PDF page is shown whole on white, an image is cropped to the square.
            Image(uiImage: picture)
                .resizable()
                .aspectRatio(contentMode: kind == .pdf ? .fit : .fill)
                .frame(width: side, height: side)
                .background(kind == .pdf ? Color.white : Color.clear)
                .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                .accessibilityLabel(name)
                .accessibilityIdentifier(identifier)
        } else {
            card
        }
    }

    private var card: some View {
        HStack(spacing: 10) {
            VStack(spacing: 1) {
                Image(systemName: icon).font(.system(size: 16, weight: .medium))
                Text(attachmentExtension(name))
                    .font(.system(size: 8, weight: .bold, design: .rounded))
                    .lineLimit(1)
            }
            .frame(width: 40, height: 44)
            .background(Color.white.opacity(0.12), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
            VStack(alignment: .leading, spacing: 2) {
                Text(name).font(.footnote).lineLimit(1)
                Text(byteText(size)).font(.caption2.monospacedDigit()).foregroundStyle(Style.secondary)
            }
            Spacer(minLength: 0)
        }
        .foregroundStyle(Style.primary)
        .padding(.horizontal, 10)
        .padding(.vertical, 8)
        .frame(width: 220, alignment: .leading)
        .background(Color.white.opacity(0.1), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .accessibilityIdentifier("attachment-card")
    }

    private var icon: String {
        switch kind {
        case .image: "photo"
        case .pdf: "doc.richtext"
        case .other: "doc"
        }
    }

    private var identifier: String {
        layout == .thumb ? "composer-attachment-image" : "bubble-attachment-image"
    }

    /// Images are read directly. PDFs get the first page from QuickLook. Either failing leaves the card.
    private func loadPicture() async {
        guard showsPicture, let fileURL else { return }
        if kind == .image {
            picture = UIImage(contentsOfFile: fileURL.path)
            return
        }
        let request = QLThumbnailGenerator.Request(
            fileAt: fileURL, size: CGSize(width: side, height: side), scale: 3, representationTypes: .thumbnail)
        picture = try? await QLThumbnailGenerator.shared.generateBestRepresentation(for: request).uiImage
    }
}
