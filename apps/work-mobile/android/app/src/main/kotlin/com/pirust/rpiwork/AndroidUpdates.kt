package com.pirust.rpiwork

import android.content.Intent
import android.content.pm.PackageInfo
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.SystemClock
import android.provider.Settings
import androidx.core.content.FileProvider
import io.flutter.plugin.common.MethodChannel
import org.json.JSONObject
import java.io.File
import java.io.IOException
import java.io.InputStream
import java.net.HttpURLConnection
import java.net.URI
import java.net.URISyntaxException
import java.security.MessageDigest
import java.util.concurrent.Executors

/** The install source is independent of the connected Work node. */
internal class AndroidUpdates(private val activity: MainActivity) {
    private data class Release(val version: String, val bytes: Long, val name: String)
    private data class ReleaseCheck(
        val version: String, val rank: Int, val candidate: Release?, val notes: String,
    )

    private val defaults = mapOf(
        "metadata" to BuildConfig.RPI_WORK_UPDATE_METADATA_URL,
        "releases" to BuildConfig.RPI_WORK_UPDATE_RELEASES_URL,
        "cdn" to BuildConfig.RPI_CDN_BASE_URL,
        "accelerator" to BuildConfig.RPI_GITHUB_DOWNLOAD_PREFIX,
    )
    private fun sourceOverride(key: String) = preferences.getString("source.$key", null).orEmpty()
    private fun source(key: String) = sourceOverride(key).ifEmpty { defaults.getValue(key) }
    private val assetHosts = BuildConfig.RPI_WORK_ANDROID_ASSET_REDIRECT_HOSTS.split(',')
        .map { it.trim().lowercase() }.filter { it.isNotEmpty() }.toSet()

    private val manager = activity.packageManager
    private val preferences = activity.getSharedPreferences("android-updates", 0)
    private val directory = File(activity.cacheDir, "updates")
    private var release: Release? = null
    private var prepared: File? = null
    private var busy = false

    fun register(channel: MethodChannel) = channel.setMethodCallHandler { call, result ->
        when (call.method) {
            "settings" -> run(result) {
                mapOf(
                    "automatic" to preferences.getBoolean("automatic", false),
                    "version" to installedPackage().versionName.orEmpty(),
                    "supported" to Build.SUPPORTED_ABIS.contains("arm64-v8a"),
                    "sources" to defaults.keys.associateWith(::sourceOverride),
                )
            }
            "setAutomatic" -> {
                val enabled = call.arguments as? Boolean
                if (enabled == null) {
                    result.error("update", "无效的自动更新设置。", null)
                } else {
                    preferences.edit().putBoolean("automatic", enabled).apply()
                    result.success(null)
                }
            }
            "setSources" -> run(result) {
                val values = call.arguments as? Map<*, *> ?: throw UpdateError("更新来源配置无效。")
                val editor = preferences.edit()
                for (key in defaults.keys) {
                    val text = (values[key] as? String)?.trim() ?: throw UpdateError("更新来源配置无效。")
                    if (text.isEmpty()) editor.remove("source.$key")
                    else editor.putString("source.$key", configuredUrl(text).toASCIIString())
                }
                if (!editor.commit()) throw IOException()
                release = null
                prepared = null
                null
            }
            "check" -> run(result) { check() }
            "download" -> run(result) {
                val request = call.arguments as? Number
                download { stage, received, total ->
                    if (request != null) activity.runOnUiThread {
                        if (!activity.isFinishing && !activity.isDestroyed) {
                            channel.invokeMethod("downloadProgress", mapOf(
                                "request" to request, "stage" to stage,
                                "received" to received, "total" to total,
                            ))
                        }
                    }
                }
                null
            }
            "install" -> run(result, complete = ::openInstaller) {
                val selected = release ?: throw UpdateError("请先检查更新。")
                val file = prepared ?: throw UpdateError("请先下载更新。")
                validatePackage(file, selected)
                file
            }
            else -> result.notImplemented()
        }
    }

    private fun <T> run(result: MethodChannel.Result, complete: (T) -> Any? = { it }, work: () -> T) {
        if (busy) {
            result.error("update", "已有更新操作正在进行。", null)
            return
        }
        busy = true
        worker.execute {
            val outcome = runCatching(work)
            activity.runOnUiThread {
                busy = false
                outcome.mapCatching(complete).fold(
                    onSuccess = result::success,
                    onFailure = { error ->
                        result.error("update", (error as? UpdateError)?.message ?: "更新失败，请检查网络或设备存储后重试。", null)
                    },
                )
            }
        }
    }

    private fun check(): Map<String, Any> {
        if (!Build.SUPPORTED_ABIS.contains("arm64-v8a")) {
            throw UpdateError("正式更新包仅支持 ARM64 设备。")
        }
        val publisher = configuredUrl(defaults.getValue("metadata"))
        val cdn = configuredUrl(source("cdn"))
        val sources = (listOfNotNull(sourceOverride("metadata").takeIf { it.isNotEmpty() }?.let(::configuredUrl)) +
            androidUpdateMetadataSources(publisher, cdn) + defaultAndroidMetadataPublisher).distinct()
        val current = versionRank(installedPackage().versionName.orEmpty())
        val (version, rank, candidate, notes) = tryAndroidUpdateSources(sources) { endpoint ->
            try {
                val metadata = JSONObject(readText(endpoint, 2 * 1024 * 1024, metadata = true))
                val tag = metadata.optString("tag_name")
                val version = tag.removePrefix("v")
                val rank = versionRank(version)
                if (tag == version || rank == null || metadata.optBoolean("draft") || metadata.optBoolean("prerelease")) {
                    throw UpdateError("无法识别更新源上的正式版本。")
                }
                val assets = metadata.getJSONArray("assets")
                val published = (0 until assets.length()).map { assets.getJSONObject(it) }
                    .filter { it.optString("state") == "uploaded" }
                val installedAsset = published.singleOrNull { it.optString("name") in APK_NAMES }
                val name = installedAsset?.optString("name").orEmpty()
                val size = installedAsset?.optLong("size") ?: 0
                val candidate = if (size in 1..MAX_APK && published.count { it.optString("name") == "$name.sha256" } == 1) {
                    Release(version, size, name).takeIf { current == null || rank > current }
                } else {
                    if (endpoint != sources.last()) throw UpdateError("更新来源配置无效。")
                    null
                }
                val notes = (metadata.opt("body") as? String).orEmpty()
                ReleaseCheck(version, rank, candidate, notes.take(MAX_NOTES).trim())
            } catch (error: org.json.JSONException) {
                throw IOException("Invalid release metadata", error)
            }
        }
        if (candidate != release) prepared = null
        release = candidate
        return when {
            candidate != null -> mapOf(
                "status" to "available", "version" to version,
                "ready" to (prepared?.isFile == true), "notes" to notes,
            )
            current != null && rank <= current -> mapOf("status" to "current")
            else -> mapOf("status" to "unpublished")
        }
    }

    private fun download(progress: (String, Long, Long) -> Unit) {
        val selected = release ?: throw UpdateError("请先检查更新。")
        if (!directory.isDirectory && !directory.mkdirs()) throw IOException()
        val target = File(directory, "v${selected.version}-${selected.name}")
        val expiry = System.currentTimeMillis() - 7L * 24 * 60 * 60 * 1000
        directory.listFiles()?.filter { it != target && it.lastModified() < expiry }?.forEach { it.delete() }
        prepared = null
        val partial = File.createTempFile("download-", ".apk", directory)
        try {
            val cdn = configuredUrl(source("cdn"))
            val accelerator = source("accelerator").takeIf { it.isNotBlank() }?.let(::configuredUrl)
            fun asset(base: URI) = URI("${base.toASCIIString().trimEnd('/')}/download/v${selected.version}/${selected.name}")
            val primary = configuredUrl(source("releases"))
            val fallback = androidUpdateSources(asset(defaultAndroidReleaseBase), cdn, accelerator)
            val candidates = (listOfNotNull(asset(primary).takeIf { sourceOverride("releases").isNotEmpty() || primary != defaultAndroidReleaseBase }) + fallback).distinct()
            var retry = false
            val verified = tryAndroidUpdateSources(candidates) { source ->
                // Each source writes a new file from byte zero.
                progress(if (retry) "retrying" else "preparing", 0L, selected.bytes)
                retry = true
                verifiedPackage(source, selected, target, partial) { stage, received ->
                    progress(stage, received, selected.bytes)
                }
            }
            if (verified != target && !verified.renameTo(target)) throw IOException()
            prepared = target
        } finally {
            partial.delete()
        }
    }

    private fun verifiedPackage(
        source: URI, selected: Release, cached: File, partial: File,
        progress: (String, Long) -> Unit,
    ): File {
        val line = readText(URI("$source.sha256"), 1024).trim()
        val expected = Regex("([a-fA-F0-9]{64})[ \\t]+\\*?${Regex.escape(selected.name)}").matchEntire(line)?.groupValues?.get(1)?.lowercase()
            ?: throw UpdateError("发布文件缺少有效的 SHA-256 校验值。")
        if (cached.isFile && cached.length() == selected.bytes) {
            progress("verifying", selected.bytes)
            if (cached.inputStream().use { digest(it, selected.bytes) } == expected) {
                validatePackage(cached, selected)
                return cached
            }
        }
        progress("downloading", 0L)
        val checksum = fetch(source) { input ->
            partial.outputStream().use { output ->
                var lastReport = SystemClock.elapsedRealtime()
                digest(input, selected.bytes) { bytes, count, received ->
                    output.write(bytes, 0, count)
                    val now = SystemClock.elapsedRealtime()
                    if (now - lastReport >= 200 || received == selected.bytes) {
                        lastReport = now
                        progress("downloading", received)
                    }
                }
            }
        }
        progress("verifying", partial.length())
        if (partial.length() != selected.bytes || checksum != expected) {
            throw UpdateError("更新包的大小或 SHA-256 校验失败。")
        }
        validatePackage(partial, selected)
        return partial
    }

    private fun validatePackage(file: File, selected: Release) {
        @Suppress("DEPRECATION")
        val archive = manager.getPackageArchiveInfo(file.path, signingFlags)
            ?: throw UpdateError("无法读取更新包，需重新下载。")
        val installed = installedPackage()
        if (archive.packageName != activity.packageName || archive.versionName != selected.version ||
            versionCode(archive) <= versionCode(installed)) {
            throw UpdateError("更新包与当前应用不匹配，或版本号偏低。")
        }
        val signers = signers(installed)
        if (signers.isEmpty() || signers != signers(archive)) {
            throw UpdateError("更新包签名与当前安装不一致。请使用同一签名的正式版本。")
        }
    }

    private fun openInstaller(file: File): String {
        if (activity.isFinishing || activity.isDestroyed || !activity.hasWindowFocus()) {
            throw UpdateError("请返回 WorkrPi 后重试安装。")
        }
        if (Build.VERSION.SDK_INT >= 26 && !manager.canRequestPackageInstalls()) {
            activity.startActivity(Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:${activity.packageName}")))
            return "permission"
        }
        val uri = FileProvider.getUriForFile(activity, "${activity.packageName}.updates", file)
        activity.startActivity(Intent(Intent.ACTION_VIEW).apply {
            setDataAndType(uri, "application/vnd.android.package-archive")
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        })
        return "installer"
    }

    @Suppress("DEPRECATION")
    private fun installedPackage(): PackageInfo = manager.getPackageInfo(activity.packageName, signingFlags)

    @Suppress("DEPRECATION")
    private val signingFlags: Int get() = if (Build.VERSION.SDK_INT >= 28) {
        PackageManager.GET_SIGNING_CERTIFICATES
    } else PackageManager.GET_SIGNATURES

    @Suppress("DEPRECATION")
    private fun versionCode(info: PackageInfo): Long = if (Build.VERSION.SDK_INT >= 28) {
        info.longVersionCode
    } else info.versionCode.toLong()

    @Suppress("DEPRECATION")
    private fun signers(info: PackageInfo): Set<String> = (if (Build.VERSION.SDK_INT >= 28) {
        info.signingInfo?.apkContentsSigners
    } else info.signatures).orEmpty().map { it.toCharsString() }.toSet()

    private fun readText(uri: URI, limit: Int, metadata: Boolean = false): String = fetch(uri, metadata) { input ->
        val bytes = input.readNBytesCompat(limit + 1)
        if (bytes.size > limit) throw IOException()
        bytes.toString(Charsets.UTF_8)
    }

    private fun InputStream.readNBytesCompat(limit: Int): ByteArray {
        val output = java.io.ByteArrayOutputStream()
        val buffer = ByteArray(8192)
        val deadline = SystemClock.elapsedRealtime() + 30_000
        while (output.size() < limit) {
            if (SystemClock.elapsedRealtime() > deadline) throw IOException()
            val count = read(buffer, 0, minOf(buffer.size, limit - output.size()))
            if (count < 0) break
            output.write(buffer, 0, count)
        }
        return output.toByteArray()
    }

    private fun digest(input: InputStream, limit: Long, write: (ByteArray, Int, Long) -> Unit = { _, _, _ -> }): String {
        val sha = MessageDigest.getInstance("SHA-256")
        val buffer = ByteArray(32 * 1024)
        val deadline = SystemClock.elapsedRealtime() + 5 * 60_000
        var total = 0L
        while (true) {
            if (SystemClock.elapsedRealtime() > deadline) throw IOException()
            val count = input.read(buffer)
            if (count < 0) break
            total += count
            if (total > limit) throw UpdateError("下载超出发布文件大小。")
            sha.update(buffer, 0, count)
            write(buffer, count, total)
        }
        return sha.digest().joinToString("") { "%02x".format(it) }
    }

    private fun configuredUrl(value: String): URI {
        val uri = try {
            URI(value)
        } catch (_: URISyntaxException) {
            throw UpdateError("更新来源配置无效。")
        }
        if (uri.scheme != "https" || uri.host == null || uri.userInfo != null ||
            uri.port !in listOf(-1, 443) || uri.rawQuery != null || uri.rawFragment != null) {
            throw UpdateError("更新来源配置无效。")
        }
        return uri
    }

    private fun <T> fetch(source: URI, metadata: Boolean = false, read: (InputStream) -> T): T {
        val hosts = if (metadata) setOf(source.host.lowercase()) else assetHosts + source.host.lowercase()
        var uri = source
        repeat(5) {
            val host = uri.host?.lowercase()
            if (uri.scheme != "https" || host == null || host !in hosts ||
                uri.userInfo != null || uri.port !in listOf(-1, 443)) {
                throw UpdateError("已拒绝非官方更新地址。")
            }
            val connection = (uri.toURL().openConnection() as HttpURLConnection).apply {
                instanceFollowRedirects = false
                connectTimeout = 12_000
                readTimeout = 20_000
                setRequestProperty("User-Agent", "RPI-Work-Android-Updater")
                if (metadata) setRequestProperty("Accept", "application/vnd.github+json")
            }
            try {
                when (connection.responseCode) {
                    200 -> return connection.inputStream.use(read)
                    301, 302, 303, 307, 308 -> {
                        if (metadata) throw IOException()
                        uri = uri.resolve(connection.getHeaderField("Location") ?: throw IOException())
                    }
                    else -> throw IOException()
                }
            } finally {
                connection.disconnect()
            }
        }
        throw IOException()
    }

    private class UpdateError(message: String) : IOException(message)

    private companion object {
        val worker = Executors.newSingleThreadExecutor { task -> Thread(task, "rpi-work-update") }
        val APK_NAMES = setOf("WorkrPi-android-arm64.apk", "rpi-work-android-arm64.apk")
        const val MAX_NOTES = 24 * 1024
        const val MAX_APK = 128L * 1024 * 1024
        val VERSION = Regex("(0|[1-9][0-9]{0,3})\\.(0|[1-9][0-9]?)\\.(0|[1-9][0-9]?)")
        fun versionRank(value: String): Int? = VERSION.matchEntire(value)?.destructured?.let { (major, minor, patch) ->
            major.toInt() * 10000 + minor.toInt() * 100 + patch.toInt()
        }
    }
}
