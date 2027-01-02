package kr.airis.app.ui

import android.webkit.WebView
import android.webkit.WebViewClient
import android.webkit.WebResourceRequest
import android.util.Base64
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.runtime.Composable
import androidx.compose.runtime.key
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView

@Composable
fun Mermaid(source: String) {
    val encoded = Base64.encodeToString(source.toByteArray(Charsets.UTF_8), Base64.NO_WRAP)
    key(source) {
        AndroidView(
            factory = { context ->
                WebView(context).apply {
                    settings.javaScriptEnabled = true
                    settings.blockNetworkLoads = true
                    settings.allowFileAccess = false
                    settings.allowContentAccess = false
                    webViewClient = object : WebViewClient() {
                        override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest) = true
                    }
                    loadDataWithBaseURL("file:///android_asset/mermaid/", """
                        <!doctype html><meta name="viewport" content="width=device-width,initial-scale=1">
                        <meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'self' file: 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; font-src data:">
                        <style>body{margin:8px;background:white;color:black}svg{max-width:100%;height:auto}</style>
                        <div id="diagram"></div><script src="mermaid.min.js"></script>
                        <script>
                        const target = document.getElementById('diagram');
                        const source = new TextDecoder().decode(Uint8Array.from(atob('$encoded'), c=>c.charCodeAt(0)));
                        mermaid.initialize({startOnLoad:false,securityLevel:'strict'});
                        mermaid.render('airis-diagram',source).then(result=>{target.innerHTML=result.svg})
                            .catch(()=>{target.textContent=source});
                        </script>
                    """.trimIndent(), "text/html", "UTF-8", null)
                }
            },
            modifier = Modifier.fillMaxWidth().height(300.dp),
            onRelease = { it.destroy() },
        )
    }
}
