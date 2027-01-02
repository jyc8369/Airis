import SwiftUI
import UIKit
import WebKit

/// One mermaid diagram, drawn by the bundled mermaid.min.js. Nothing is loaded from the network.
/// A source that cannot be drawn is shown as text.
struct MermaidView: View {
    let source: String
    @State private var height: CGFloat = 120

    var body: some View {
        MermaidWeb(source: source, height: $height)
            .frame(height: height)
            .frame(maxWidth: .infinity)
            .background(Color.white)
            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
            .accessibilityLabel("Diagram")
            .accessibilityIdentifier("mermaid")
    }
}

private struct MermaidWeb: UIViewRepresentable {
    let source: String
    @Binding var height: CGFloat

    private static let script: String? = Bundle.main.url(forResource: "mermaid.min", withExtension: "js")
        .flatMap { try? String(contentsOf: $0, encoding: .utf8) }

    private static let page = """
    <!doctype html><meta name="viewport" content="width=device-width,initial-scale=1">
    <meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; img-src data:; font-src data:">
    <style>body{margin:8px;background:white;color:black;white-space:pre-wrap;font:12px monospace}#d{white-space:normal}svg{max-width:100%;height:auto}</style>
    <div id="d"></div>
    """

    private static let render = """
    const target = document.getElementById('d');
    try {
        mermaid.initialize({startOnLoad: false, securityLevel: 'strict'});
        const result = await mermaid.render('airis-diagram', source);
        target.innerHTML = result.svg;
    } catch (e) {
        target.style.whiteSpace = 'pre-wrap';
        target.textContent = source;
    }
    return target.getBoundingClientRect().height;
    """

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    func makeUIView(context: Context) -> WKWebView {
        let configuration = WKWebViewConfiguration()
        configuration.websiteDataStore = .nonPersistent()
        if let script = Self.script {
            configuration.userContentController.addUserScript(
                WKUserScript(source: script, injectionTime: .atDocumentEnd, forMainFrameOnly: true))
        }
        let view = WKWebView(frame: .zero, configuration: configuration)
        view.navigationDelegate = context.coordinator
        view.isOpaque = false
        view.backgroundColor = .white
        return view
    }

    func updateUIView(_ view: WKWebView, context: Context) {
        context.coordinator.parent = self
        guard context.coordinator.loaded != source else { return }
        context.coordinator.loaded = source
        view.loadHTMLString(Self.page, baseURL: nil)
    }

    final class Coordinator: NSObject, WKNavigationDelegate {
        var parent: MermaidWeb
        var loaded: String?

        init(_ parent: MermaidWeb) { self.parent = parent }

        func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction) async -> WKNavigationActionPolicy {
            // Only the page loaded here: a link in a diagram goes nowhere.
            let own = action.navigationType == .other && action.request.url?.absoluteString == "about:blank"
            return own ? .allow : .cancel
        }

        func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
            let source = parent.source
            Task { @MainActor [weak self] in
                let result = try? await webView.callAsyncJavaScript(
                    MermaidWeb.render, arguments: ["source": source], contentWorld: .page)
                guard let self, let measured = result as? Double else { return }
                // A taller diagram scrolls inside its box.
                parent.height = min(max(CGFloat(measured) + 16, 60), 480)
            }
        }
    }
}
