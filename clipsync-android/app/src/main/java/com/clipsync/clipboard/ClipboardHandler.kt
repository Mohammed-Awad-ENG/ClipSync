package com.clipsync.clipboard

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Matrix
import android.net.Uri
import android.os.Build
import androidx.core.content.FileProvider
import androidx.exifinterface.media.ExifInterface
import timber.log.Timber
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.InputStream
import kotlin.math.max
import kotlin.math.roundToInt

sealed class LocalClip {
    data class Text(val text: String) : LocalClip()
    data class ImageWebp(val webpBytes: ByteArray) : LocalClip()
}

class ClipboardHandler(private val context: Context) {
    private val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
    private val imageCacheDir = File(context.cacheDir, "clipsync_images").apply { mkdirs() }

    fun readCurrentClip(includeImages: Boolean = true): LocalClip? {
        val clip = clipboard.primaryClip ?: return null
        val isSensitive = clip.description.extras
            ?.getBoolean("android.content.extra.IS_SENSITIVE", false) == true
        if (isSensitive) return null
        if (clip.itemCount == 0) return null
        val item = clip.getItemAt(0)

        val uri = item.uri
        if (includeImages && uri != null) {
            val mime = context.contentResolver.getType(uri)
            if (mime != null && mime.startsWith("image/")) {
                val webp = encodeUriToWebp(uri)
                if (webp != null) return LocalClip.ImageWebp(webp)
            }
        }

        val text = item.coerceToText(context)?.toString()
        if (!text.isNullOrEmpty()) {
            return LocalClip.Text(text)
        }
        return null
    }

    fun writeText(text: String) {
        clipboard.setPrimaryClip(ClipData.newPlainText("ClipSync", text))
    }

    fun writeImageWebp(webpBytes: ByteArray, sha256Prefix: String) {
        pruneOldImages()
        val file = File(imageCacheDir, "clip_$sha256Prefix.webp")
        file.writeBytes(webpBytes)
        val uri = FileProvider.getUriForFile(context, "${context.packageName}.fileprovider", file)
        val clip = ClipData.newUri(context.contentResolver, "ClipSync Image", uri)
        clipboard.setPrimaryClip(clip)
    }

    fun encodeUriToWebp(uri: Uri, maxDim: Int = 1920, quality: Int = 80): ByteArray? {
        return try {
            val orientation = context.contentResolver.openInputStream(uri)?.use { stream ->
                ExifInterface(stream).getAttributeInt(
                    ExifInterface.TAG_ORIENTATION,
                    ExifInterface.ORIENTATION_NORMAL,
                )
            } ?: ExifInterface.ORIENTATION_NORMAL

            val rawBitmap = context.contentResolver.openInputStream(uri)?.use { stream ->
                decodeSampledBitmap(stream, maxDim)
            } ?: return null

            val rotated = applyExifOrientation(rawBitmap, orientation)
            val resized = resizeIfNeeded(rotated, maxDim)
            val baos = ByteArrayOutputStream()
            val format = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                Bitmap.CompressFormat.WEBP_LOSSY
            } else {
                @Suppress("DEPRECATION")
                Bitmap.CompressFormat.WEBP
            }
            resized.compress(format, quality, baos)
            if (resized !== rotated) resized.recycle()
            if (rotated !== rawBitmap) rotated.recycle()
            rawBitmap.recycle()
            baos.toByteArray()
        } catch (t: Throwable) {
            Timber.w(t, "Failed to encode image URI to WebP")
            null
        }
    }

    private fun decodeSampledBitmap(stream: InputStream, maxDim: Int): Bitmap? {
        val bytes = stream.readBytes()
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
        var sampleSize = 1
        while (bounds.outWidth / sampleSize > maxDim * 2 || bounds.outHeight / sampleSize > maxDim * 2) {
            sampleSize *= 2
        }
        val opts = BitmapFactory.Options().apply { inSampleSize = sampleSize }
        return BitmapFactory.decodeByteArray(bytes, 0, bytes.size, opts)
    }

    private fun resizeIfNeeded(bmp: Bitmap, maxDim: Int): Bitmap {
        val largest = max(bmp.width, bmp.height)
        if (largest <= maxDim) return bmp
        val scale = maxDim.toFloat() / largest.toFloat()
        val w = (bmp.width * scale).roundToInt().coerceAtLeast(1)
        val h = (bmp.height * scale).roundToInt().coerceAtLeast(1)
        return Bitmap.createScaledBitmap(bmp, w, h, true)
    }

    private fun applyExifOrientation(bmp: Bitmap, orientation: Int): Bitmap {
        val matrix = Matrix()
        when (orientation) {
            ExifInterface.ORIENTATION_ROTATE_90 -> matrix.postRotate(90f)
            ExifInterface.ORIENTATION_ROTATE_180 -> matrix.postRotate(180f)
            ExifInterface.ORIENTATION_ROTATE_270 -> matrix.postRotate(270f)
            ExifInterface.ORIENTATION_FLIP_HORIZONTAL -> matrix.preScale(-1f, 1f)
            ExifInterface.ORIENTATION_FLIP_VERTICAL -> matrix.preScale(1f, -1f)
            else -> return bmp
        }
        return Bitmap.createBitmap(bmp, 0, 0, bmp.width, bmp.height, matrix, true)
    }

    private fun pruneOldImages(maxFiles: Int = 10) {
        val files = imageCacheDir.listFiles()?.sortedByDescending { it.lastModified() } ?: return
        if (files.size >= maxFiles) {
            files.drop(maxFiles - 1).forEach { it.delete() }
        }
    }
}
