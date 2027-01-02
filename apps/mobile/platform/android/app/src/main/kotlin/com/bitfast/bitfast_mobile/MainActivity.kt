package com.bitfast.bitfast_mobile

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.provider.OpenableColumns
import android.view.WindowManager
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel

/**
 * The two platform services the Dart side needs.
 *
 * 1. `pickFile` opens the Storage Access Framework picker and returns a **file
 *    descriptor**, not a byte array and not a cached copy. `detachFd()` hands
 *    ownership of the descriptor to Rust, which reads the file chunk by chunk
 *    and closes it when the transfer ends. That is what lets a 20 GB video go
 *    straight from a cloud provider to the host without passing through Dart
 *    memory or a temporary copy in the app's cache.
 * 2. `keepAwake` keeps the screen on while a foreground transfer runs (only used
 *    on platforms without a background service).
 * 3. `bitfast/background` starts, updates and stops [TransferService], the
 *    foreground service that keeps a transfer alive with the screen off.
 */
class MainActivity : FlutterActivity() {
    private val channelName = "bitfast/files"
    private val backgroundChannelName = "bitfast/background"
    private val pickRequestCode = 4711
    private val notificationRequestCode = 4712
    private var pendingResult: MethodChannel.Result? = null
    private var pendingPermissionResult: MethodChannel.Result? = null
    private var serviceRunning = false

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, channelName)
            .setMethodCallHandler { call, result ->
                when (call.method) {
                    "pickFile" -> pickFile(result)
                    "keepAwake" -> {
                        setKeepAwake(call.argument<Boolean>("enabled") ?: false)
                        result.success(null)
                    }
                    else -> result.notImplemented()
                }
            }
        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, backgroundChannelName)
            .setMethodCallHandler { call, result ->
                when (call.method) {
                    "start" -> startTransferService(call, result)
                    "update" -> updateTransferService(call, result)
                    "stop" -> {
                        serviceRunning = false
                        TransferService.send(this, TransferService.ACTION_STOP)
                        result.success(null)
                    }
                    "requestNotificationPermission" -> requestNotificationPermission(result)
                    else -> result.notImplemented()
                }
            }
    }

    private fun startTransferService(call: MethodCall, result: MethodChannel.Result) {
        val label = call.argument<String>("label") ?: "Transfer"
        val total = (call.argument<Number>("totalBytes") ?: 0).toLong()
        try {
            TransferService.send(
                this,
                TransferService.ACTION_START,
                mapOf(
                    TransferService.EXTRA_LABEL to label,
                    TransferService.EXTRA_TRANSFERRED to 0L,
                    TransferService.EXTRA_TOTAL to total,
                ),
            )
            serviceRunning = true
            result.success(true)
        } catch (error: Exception) {
            // Android 12+ refuses a foreground start from the background, and a
            // stripped build may have no service class. The Dart side falls back
            // to keeping the screen on, so this is reported, not thrown.
            serviceRunning = false
            result.success(false)
        }
    }

    private fun updateTransferService(call: MethodCall, result: MethodChannel.Result) {
        if (!serviceRunning) {
            // Never start a plain service just to redraw: it would leave a
            // running service with no foreground state and no stop.
            result.success(null)
            return
        }
        val transferred = (call.argument<Number>("transferredBytes") ?: 0).toLong()
        val total = (call.argument<Number>("totalBytes") ?: 0).toLong()
        TransferService.send(
            this,
            TransferService.ACTION_UPDATE,
            mapOf(
                TransferService.EXTRA_TRANSFERRED to transferred,
                TransferService.EXTRA_TOTAL to total,
            ),
        )
        result.success(null)
    }

    private fun requestNotificationPermission(result: MethodChannel.Result) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) {
            result.success(true)
            return
        }
        if (checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED) {
            result.success(true)
            return
        }
        if (pendingPermissionResult != null) {
            result.success(false)
            return
        }
        pendingPermissionResult = result
        requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), notificationRequestCode)
    }

    override fun onRequestPermissionsResult(
        requestCode: Int,
        permissions: Array<out String>,
        grantResults: IntArray,
    ) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        if (requestCode != notificationRequestCode) {
            return
        }
        val result = pendingPermissionResult ?: return
        pendingPermissionResult = null
        result.success(grantResults.isNotEmpty() && grantResults[0] == PackageManager.PERMISSION_GRANTED)
    }

    private fun pickFile(result: MethodChannel.Result) {
        if (pendingResult != null) {
            result.error("busy", "A file picker is already open.", null)
            return
        }
        pendingResult = result
        val intent = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
            addCategory(Intent.CATEGORY_OPENABLE)
            type = "*/*"
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }
        startActivityForResult(intent, pickRequestCode)
    }

    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode != pickRequestCode) {
            return
        }
        val result = pendingResult ?: return
        pendingResult = null
        val uri: Uri? = data?.data
        if (resultCode != Activity.RESULT_OK || uri == null) {
            result.success(null)
            return
        }
        try {
            val size = querySize(uri)
            val descriptor = contentResolver.openFileDescriptor(uri, "r")
            if (descriptor == null) {
                result.error("unreadable", "The provider did not return a file.", null)
                return
            }
            // Prefer the provider's reported size; fall back to the descriptor's.
            val resolved = descriptor.use { handle ->
                if (size > 0) size else handle.statSize
            }
            if (resolved <= 0) {
                descriptor.close()
                result.error(
                    "unknown_size",
                    "This provider does not report a file size, so the transfer " +
                        "cannot be chunked. Save the file to the device first.",
                    null,
                )
                return
            }
            val name = queryName(uri) ?: "file"
            // Ownership moves to Rust from here on.
            val fd = descriptor.detachFd()
            result.success(mapOf("fd" to fd, "name" to name, "sizeBytes" to resolved))
        } catch (error: Exception) {
            result.error("unreadable", error.message ?: "Could not open the file.", null)
        }
    }

    private fun queryName(uri: Uri): String? =
        contentResolver
            .query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
            ?.use { cursor -> if (cursor.moveToFirst()) cursor.getString(0) else null }

    private fun querySize(uri: Uri): Long =
        contentResolver
            .query(uri, arrayOf(OpenableColumns.SIZE), null, null, null)
            ?.use { cursor -> if (cursor.moveToFirst() && !cursor.isNull(0)) cursor.getLong(0) else -1L }
            ?: -1L

    private fun setKeepAwake(enabled: Boolean) {
        if (enabled) {
            window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        } else {
            window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        }
    }
}
