package app.stowage.stowage

import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.OpenableColumns
import io.flutter.embedding.android.FlutterFragmentActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel
import java.io.File
import java.util.UUID
import kotlin.concurrent.thread

/** Fragment activity (needed for biometrics) that accepts files from the share sheet. */
class MainActivity : FlutterFragmentActivity() {
    private val received = mutableListOf<String>()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (savedInstanceState == null) receive(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        receive(intent)
    }

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "stowage/share")
            .setMethodCallHandler { call, result ->
                if (call.method == "take") {
                    synchronized(received) {
                        result.success(ArrayList(received))
                        received.clear()
                    }
                } else {
                    result.notImplemented()
                }
            }
        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "stowage/transfer_service")
            .setMethodCallHandler { call, result ->
                when (call.method) {
                    "start" -> {
                        val text = call.argument<String>("text") ?: "Transfers in progress…"
                        val svc = Intent(this, TransferService::class.java).apply {
                            action = TransferService.ACTION_START
                            putExtra(TransferService.EXTRA_TEXT, text)
                        }
                        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                            startForegroundService(svc)
                        } else {
                            startService(svc)
                        }
                        result.success(null)
                    }
                    "stop" -> {
                        val svc = Intent(this, TransferService::class.java).apply {
                            action = TransferService.ACTION_STOP
                        }
                        startService(svc)
                        result.success(null)
                    }
                    else -> result.notImplemented()
                }
            }
    }

    @Suppress("DEPRECATION")
    private fun receive(intent: Intent?) {
        val uris: List<Uri> = when (intent?.action) {
            Intent.ACTION_SEND -> listOfNotNull(intent.getParcelableExtra(Intent.EXTRA_STREAM) as? Uri)
            Intent.ACTION_SEND_MULTIPLE ->
                intent.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM).orEmpty()
            else -> return
        }
        // Only content URIs: a file:// URI could point at this app's own private data.
        val safe = uris.filter { it.scheme == "content" }
        thread {
            for (uri in safe) {
                try {
                    val folder = File(cacheDir, "shared/${UUID.randomUUID()}").apply { mkdirs() }
                    val target = File(folder, safeName(uri))
                    contentResolver.openInputStream(uri)?.use { input ->
                        target.outputStream().use { input.copyTo(it) }
                        synchronized(received) { received.add(target.absolutePath) }
                    }
                } catch (_: Exception) {
                    // The sending app withdrew access or the disk is full; skip the file.
                }
            }
        }
    }

    /** The sender chooses the display name, so strip anything path-like. */
    private fun safeName(uri: Uri): String {
        val name = contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
            ?.use { if (it.moveToFirst()) it.getString(0) else null }
        val clean = name.orEmpty().replace(Regex("[\\\\/:*?\"<>|\\p{Cntrl}]"), "_").trim().takeLast(120)
        return if (clean.isEmpty() || clean == "." || clean == "..") "shared-file" else clean
    }
}
