package com.pirust.rpiwork

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.PowerManager
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import io.flutter.plugin.common.MethodChannel

/** Keeps the existing Flutter sender alive. No message or credential crosses this channel. */
class FollowUpService : Service() {
    companion object {
        private const val CHANNEL = "work_follow_up_delivery"
        private const val ID = 0x5755
        private const val MAX_WAIT_MS = 30L * 60 * 1000
        private var token: Number? = null
        private var completion: MethodChannel.Result? = null
        val pending: Boolean get() = token != null

        fun register(context: Context, channel: MethodChannel) {
            channel.setMethodCallHandler { call, result ->
                when (call.method) {
                    "start" -> {
                        finish()
                        token = call.arguments as Number
                        completion = result
                        try {
                            ContextCompat.startForegroundService(context, Intent(context, FollowUpService::class.java))
                        } catch (_: RuntimeException) {
                            finish()
                        }
                    }
                    "end" -> {
                        if (call.arguments == token) stop(context)
                        result.success(null)
                    }
                    else -> result.notImplemented()
                }
            }
        }

        private fun finish() {
            val reply = completion
            completion = null
            token = null
            reply?.success(null)
        }

        fun stop(context: Context) {
            finish()
            context.stopService(Intent(context, FollowUpService::class.java))
        }
    }

    private var wakeLock: PowerManager.WakeLock? = null
    private var owner: Number? = null
    private val timer = Handler(Looper.getMainLooper())
    private val expire = Runnable { stopSelf() }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        owner = token
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                getSystemService(NotificationManager::class.java).createNotificationChannel(
                    NotificationChannel(CHANNEL, "WorkrPi · 后续消息", NotificationManager.IMPORTANCE_LOW),
                )
            }
            val open = Intent(this, MainActivity::class.java).setAction(Intent.ACTION_MAIN)
                .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP)
            val notification = NotificationCompat.Builder(this, CHANNEL)
                .setSmallIcon(R.drawable.ic_task_notification)
                .setContentTitle("WorkrPi")
                .setContentText(if (getSharedPreferences("work_language", MODE_PRIVATE).getString("locale", null) == "en")
                    "Waiting to deliver follow-up messages" else "正在等待发送后续消息")
                .setOngoing(true)
                .setSilent(true)
                .setContentIntent(PendingIntent.getActivity(this, ID, open, PendingIntent.FLAG_IMMUTABLE))
                .build()
            ServiceCompat.startForeground(this, ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)
            if (owner == null) {
                stopSelf(startId)
            } else if (wakeLock == null) {
                wakeLock = getSystemService(PowerManager::class.java)
                    .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "WorkrPi:FollowUp")
                wakeLock?.acquire(MAX_WAIT_MS)
                timer.postDelayed(expire, MAX_WAIT_MS)
            }
        } catch (_: RuntimeException) {
            finish()
            stopSelf(startId)
        }
        return START_NOT_STICKY
    }

    override fun onTimeout(startId: Int, fgsType: Int) {
        stopSelf(startId)
    }

    override fun onDestroy() {
        timer.removeCallbacks(expire)
        wakeLock?.let { if (it.isHeld) it.release() }
        if (owner == token) finish()
        super.onDestroy()
    }
}
