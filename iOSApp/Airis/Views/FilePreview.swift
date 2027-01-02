import QuickLook
import SwiftUI

extension View {
    /// Full-screen QuickLook (which zooms images) with a Done button.
    func fileViewer(_ url: Binding<URL?>) -> some View {
        fullScreenCover(isPresented: Binding(get: { url.wrappedValue != nil }, set: { if !$0 { url.wrappedValue = nil } })) {
            if let file = url.wrappedValue {
                NavigationStack {
                    FilePreview(url: file)
                        .ignoresSafeArea(edges: .bottom)
                        .navigationTitle(file.lastPathComponent)
                        .navigationBarTitleDisplayMode(.inline)
                        .toolbar { Button("Done") { url.wrappedValue = nil } }
                }
            }
        }
    }
}

/// QuickLook for one local file, shown full screen. Wraps QLPreviewController directly.
struct FilePreview: UIViewControllerRepresentable {
    let url: URL

    func makeCoordinator() -> Coordinator { Coordinator(url) }

    func makeUIViewController(context: Context) -> QLPreviewController {
        let controller = QLPreviewController()
        controller.dataSource = context.coordinator
        return controller
    }

    func updateUIViewController(_ controller: QLPreviewController, context: Context) {}

    final class Coordinator: NSObject, QLPreviewControllerDataSource {
        let url: URL

        init(_ url: URL) { self.url = url }

        func numberOfPreviewItems(in controller: QLPreviewController) -> Int { 1 }

        func previewController(_ controller: QLPreviewController, previewItemAt index: Int) -> QLPreviewItem {
            url as NSURL
        }
    }
}
