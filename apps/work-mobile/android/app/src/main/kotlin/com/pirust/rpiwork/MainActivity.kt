package com.pirust.rpiwork

import android.content.ClipboardManager
import android.net.Uri
import android.provider.OpenableColumns
import android.view.DragEvent
import android.view.View
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel
import java.io.ByteArrayOutputStream
import java.io.IOException
import kotlin.concurrent.thread

class MainActivity : FlutterActivity() {
    private var networkMonitor: NetworkMonitor? = null
    private var deliveryChannel: MethodChannel? = null
    private var taskNotifications: TaskNotifications? = null
    private var replySpeech: ReplySpeech? = null
    private var dropChannel: MethodChannel? = null
    private var dropTarget: Int? = null
    private var dragTarget: Int? = null
    private var dropPending = false
    private var readingFullscreen = false

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        flutterEngine.platformViewsController.registry.registerViewFactory(
            "rpi_work/html_preview", HtmlPreviewFactory(),
        )
        networkMonitor = NetworkMonitor(this, flutterEngine.dartExecutor.binaryMessenger)
        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "rpi_work/app_info")
            .setMethodCallHandler { call, result ->
                if (call.method == "version") result.success(BuildConfig.VERSION_NAME)
                else if (call.method == "model") result.success(android.os.Build.MODEL)
                else result.notImplemented()
            }
        dropChannel = MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "rpi_work/external_drop").apply {
            setMethodCallHandler { call, result ->
                if (call.method == "target") {
                    dropTarget = call.arguments as? Int
                    result.success(null)
                } else result.notImplemented()
            }
        }
        deliveryChannel = MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "rpi_work/follow_up_delivery").also {
            FollowUpService.register(applicationContext, it)
        }
        taskNotifications = TaskNotifications(this,
            MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "rpi_work/task_notifications"),
        )
        replySpeech = ReplySpeech(
            this,
            MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "rpi_work/reply_read_aloud"),
        )
        AndroidUpdates(this).register(
            MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "rpi_work/android_updates"),
        )
        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "rpi_work/reading_mode")
            .setMethodCallHandler { call, result ->
                if (call.method != "set") {
                    result.notImplemented()
                    return@setMethodCallHandler
                }
                val enabled = call.arguments as? Boolean
                if (enabled == null) {
                    result.error("invalid_reading_mode", null, null)
                } else {
                    readingFullscreen = enabled
                    updateReadingSystemBars()
                    result.success(null)
                }
            }
        val language = getSharedPreferences("work_language", MODE_PRIVATE)
        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "rpi_work/language")
            .setMethodCallHandler { call, result ->
                when (call.method) {
                    "get" -> result.success(language.getString("locale", null))
                    "set" -> {
                        val code = call.arguments as? String
                        if (code != "zh" && code != "en") {
                            result.error("invalid_language", null, null)
                        } else {
                            language.edit().putString("locale", code).apply()
                            result.success(null)
                        }
                    }
                    else -> result.notImplemented()
                }
            }
        val presentation = getSharedPreferences("conversation_presentation", MODE_PRIVATE)
        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "rpi_work/conversation_presentation")
            .setMethodCallHandler { call, result ->
                when (call.method) {
                    "getAggregateActivity" -> result.success(presentation.getBoolean("aggregate_activity", true))
                    "setAggregateActivity" -> {
                        val enabled = call.arguments as? Boolean
                        if (enabled == null) {
                            result.error("invalid_preference", null, null)
                        } else {
                            presentation.edit().putBoolean("aggregate_activity", enabled).apply()
                            result.success(null)
                        }
                    }
                    else -> result.notImplemented()
                }
            }
        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "rpi_work/clipboard_attachments")
            .setMethodCallHandler { call, result ->
                if (call.method != "read") {
                    result.notImplemented()
                    return@setMethodCallHandler
                }
                val clipboard = getSystemService(ClipboardManager::class.java)
                val clip = clipboard.primaryClip
                val uris = (0 until (clip?.itemCount ?: 0)).mapNotNull { index ->
                    clip?.getItemAt(index)?.uri?.takeIf { it.scheme == "content" }
                }
                if (uris.size > 8) {
                    result.error("clipboard", "最多可添加 8 个附件。", null)
                    return@setMethodCallHandler
                }
                thread(name = "clipboard-attachments") {
                    try {
                        val items = readAttachments(uris)
                        runOnUiThread { result.success(items) }
                    } catch (error: Exception) {
                        val message = if (error is AttachmentTooLarge) {
                            "文本附件超过 32 KiB 上限。"
                        } else {
                            "无法读取剪贴板中的文件。请重新复制后再试。"
                        }
                        runOnUiThread { result.error("clipboard", message, null) }
                    }
                }
            }
    }

    private fun updateReadingSystemBars() {
        val controller = WindowCompat.getInsetsController(window, window.decorView)
        val bars = WindowInsetsCompat.Type.systemBars()
        if (readingFullscreen) {
            controller.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
            controller.hide(bars)
        } else {
            controller.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_DEFAULT
            controller.show(bars)
        }
    }

    override fun onPostResume() {
        super.onPostResume()
        if (readingFullscreen) updateReadingSystemBars()
    }

    override fun onStart() {
        super.onStart()
        networkMonitor?.setForeground(true)
        findViewById<View>(FLUTTER_VIEW_ID)?.setOnDragListener(::onAttachmentDrag)
        replySpeech?.setForeground(true)
    }

    override fun onStop() {
        networkMonitor?.setForeground(false)
        replySpeech?.setForeground(false)
        super.onStop()
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<String>, grantResults: IntArray) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        taskNotifications?.onPermissionResult(requestCode)
    }

    override fun cleanUpFlutterEngine(flutterEngine: FlutterEngine) {
        networkMonitor?.close()
        networkMonitor = null
        dropChannel?.setMethodCallHandler(null)
        dropChannel = null
        dropTarget = null
        findViewById<View>(FLUTTER_VIEW_ID)?.setOnDragListener(null)
        FollowUpService.stop(applicationContext)
        deliveryChannel?.setMethodCallHandler(null)
        deliveryChannel = null
        taskNotifications?.close()
        taskNotifications = null
        replySpeech?.close()
        replySpeech = null
        super.cleanUpFlutterEngine(flutterEngine)
    }

    private fun onAttachmentDrag(view: View, event: DragEvent): Boolean {
        when (event.action) {
            DragEvent.ACTION_DRAG_STARTED -> {
                dragTarget = dropTarget
                return dragTarget != null && !dropPending && event.localState == null
            }
            DragEvent.ACTION_DRAG_ENDED -> dragTarget = null
            DragEvent.ACTION_DROP -> {
                val token = dragTarget ?: return false
                if (dropTarget != token || dropPending) return false
                val clip = event.clipData ?: return false
                val scale = view.resources.displayMetrics.density
                val payload = mutableMapOf<String, Any>("token" to token, "x" to event.x / scale, "y" to event.y / scale)
                if (clip.itemCount !in 1..8) {
                    dropChannel?.invokeMethod("drop", payload)
                    return false
                }
                val uris = (0 until clip.itemCount).map { index ->
                    clip.getItemAt(index).uri?.takeIf { it.scheme == "content" } ?: return false
                }
                val grant = requestDragAndDropPermissions(event)
                dropPending = true
                thread(name = "drop-attachments") {
                    try {
                        payload["items"] = readAttachments(uris)
                    } catch (_: Exception) {
                        // An absent batch reports failure without disclosing provider details.
                    } finally {
                        runOnUiThread {
                            grant?.release()
                            dropPending = false
                            if (dropTarget == token) dropChannel?.invokeMethod("drop", payload)
                        }
                    }
                }
            }
        }
        return true
    }

    private fun readAttachments(uris: List<Uri>) = uris.map(::readAttachment)

    private fun readAttachment(uri: Uri): Map<String, Any> {
        val name = contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
            ?.use { cursor -> if (cursor.moveToFirst()) cursor.getString(0) else null }
            ?: when (contentResolver.getType(uri)) {
                "image/png" -> "粘贴图片.png"
                "image/jpeg" -> "粘贴图片.jpg"
                else -> uri.lastPathSegment ?: "粘贴附件"
            }
        val bytes = contentResolver.openInputStream(uri)?.use { input ->
            val output = ByteArrayOutputStream()
            val buffer = ByteArray(8192)
            var checked = false
            while (true) {
                val count = input.read(buffer)
                if (count == -1) break
                output.write(buffer, 0, count)
                if (!checked && output.size() > 32 * 1024) {
                    val prefix = output.toByteArray()
                    val png = byteArrayOf(-119, 80, 78, 71, 13, 10, 26, 10)
                    val jpeg = byteArrayOf(-1, -40, -1)
                    if (!prefix.copyOf(8).contentEquals(png) && !prefix.copyOf(3).contentEquals(jpeg)) {
                        throw AttachmentTooLarge()
                    }
                    checked = true
                }
            }
            output.toByteArray()
        } ?: throw IOException("Clipboard item has no readable content")
        return mapOf("name" to name, "bytes" to bytes)
    }

    private class AttachmentTooLarge : IOException()
}
