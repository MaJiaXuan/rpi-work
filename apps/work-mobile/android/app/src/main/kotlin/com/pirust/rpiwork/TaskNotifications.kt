package com.pirust.rpiwork

import android.Manifest
import android.app.Activity
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import io.flutter.plugin.common.MethodChannel

internal class TaskNotifications(private val activity: Activity, private val channel: MethodChannel) {
    private companion object {
        const val CHANNEL_ID = "work_task_alerts"
        const val PERMISSION_REQUEST = 0x5754
    }

    private var pending: MethodChannel.Result? = null
    private val manager = NotificationManagerCompat.from(activity)

    init {
        channel.setMethodCallHandler { call, result ->
            when (call.method) {
                "requestPermission" -> requestPermission(result)
                "post" -> {
                    val kind = call.argument<String>("kind")
                    val message = call.argument<String>("message")
                    val supported = kind == "input" || kind == "failed" || kind == "completed"
                    if (kind == null || !supported || message.isNullOrBlank()) result.success(false)
                    else result.success(post(kind, message,
                        call.argument<Boolean>("sound") == true,
                        call.argument<Boolean>("vibration") == true,
                    ))
                }
                else -> result.notImplemented()
            }
        }
    }

    private fun enabled(): Boolean {
        if (!manager.areNotificationsEnabled()) return false
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val service = activity.getSystemService(NotificationManager::class.java)
            if (service.getNotificationChannel(CHANNEL_ID)?.importance == NotificationManager.IMPORTANCE_NONE) return false
        }
        return true
    }

    private fun requestPermission(result: MethodChannel.Result) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            activity.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            if (pending != null) {
                result.success(false)
                return
            }
            pending = result
            activity.requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), PERMISSION_REQUEST)
        } else {
            result.success(enabled())
        }
    }

    fun onPermissionResult(requestCode: Int) {
        if (requestCode != PERMISSION_REQUEST) return
        pending?.success(enabled())
        pending = null
    }

    private fun post(kind: String, message: String, sound: Boolean, vibration: Boolean): Boolean {
        if (!enabled()) return false
        // Android locks channel sound and vibration after first creation.
        val channelId = when {
            sound && vibration -> "${CHANNEL_ID}_both"
            sound -> "${CHANNEL_ID}_sound"
            vibration -> "${CHANNEL_ID}_vibration"
            else -> CHANNEL_ID
        }
        val defaults = (if (sound) Notification.DEFAULT_SOUND else 0) or
            (if (vibration) Notification.DEFAULT_VIBRATE else 0)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val importance = if (defaults == 0) NotificationManager.IMPORTANCE_LOW else NotificationManager.IMPORTANCE_DEFAULT
            activity.getSystemService(NotificationManager::class.java).createNotificationChannel(
                NotificationChannel(channelId, "WorkrPi", importance).apply {
                    if (!sound) setSound(null, null)
                    enableVibration(vibration)
                },
            )
        }
        val open = Intent(activity, MainActivity::class.java).setAction(Intent.ACTION_MAIN)
            .addCategory(Intent.CATEGORY_LAUNCHER)
            .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP)
        val notification = NotificationCompat.Builder(activity, channelId)
            .setSmallIcon(R.drawable.ic_task_notification)
            .setContentTitle("WorkrPi")
            .setContentText(message)
            .setDefaults(defaults)
            .setAutoCancel(true)
            .setContentIntent(PendingIntent.getActivity(activity, 0, open, PendingIntent.FLAG_IMMUTABLE))
            .build()
        return try {
            manager.notify("work-task-$kind", 1, notification)
            true
        } catch (_: SecurityException) {
            false // Permission may be revoked after enabled() returns.
        }
    }

    fun close() {
        pending?.success(false)
        pending = null
        channel.setMethodCallHandler(null)
    }
}
