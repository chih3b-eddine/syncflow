package com.syncflow.app

import android.graphics.Bitmap
import android.graphics.ImageDecoder
import android.graphics.SurfaceTexture
import android.graphics.pdf.PdfRenderer
import android.media.MediaPlayer
import android.os.ParcelFileDescriptor
import android.view.Surface
import android.view.TextureView
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderDefaults
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalLifecycleOwner
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import com.syncflow.engine.FileKind
import com.syncflow.engine.kindOf
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext

/** A picture, a song or video player, PDF pages, or a placeholder for anything else. */
@Composable
fun Preview(file: File) {
    if (!file.isFile) {
        Note("This file is no longer there.")
        return
    }
    val kind = remember(file) { kindOf(file.name) }
    when {
        file.extension.lowercase() == "pdf" -> PdfPreview(file)
        kind == FileKind.MUSIC || kind == FileKind.VIDEOS -> MediaPreview(file, kind == FileKind.VIDEOS)
        kind == FileKind.PHOTOS -> ImagePreview(file)
        else -> NoPreview(file)
    }
    Note("${formatBytes(file.length())} · modified ${day(file.lastModified() / 1000.0)}")
}

@Composable
private fun Loading() {
    Box(Modifier.fillMaxWidth().padding(vertical = 40.dp), Alignment.Center) { InfinitySpinner(56.dp) }
}

@Composable
private fun NoPreview(file: File) {
    Column(
        Modifier.fillMaxWidth().padding(vertical = 20.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Column(
            Modifier.size(150.dp, 180.dp).clip(RoundedCornerShape(26.dp)).background(ButtonBrush),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.Center,
        ) {
            Symbol(Glyphs.file, size = 64.dp, color = Color.White)
            val extension = file.extension.uppercase().ifEmpty { "FILE" }
            Label(extension, size = 20.sp, weight = FontWeight.Bold, color = Color.White, lines = 1)
        }
        Note("No preview for this file.")
    }
}

@Composable
private fun ImagePreview(file: File) {
    // null while loading, then success or failure.
    val loaded by produceState<Result<Bitmap>?>(null, file) {
        value = withContext(Dispatchers.IO) {
            runCatching {
                ImageDecoder.decodeBitmap(ImageDecoder.createSource(file)) { decoder, info, _ ->
                    // Large photos are scaled down to about a screen.
                    decoder.setTargetSampleSize(maxOf(1, maxOf(info.size.width, info.size.height) / 1600))
                    decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
                }
            }
        }
    }
    val result = loaded ?: return Loading()
    val bitmap = result.getOrNull() ?: return NoPreview(file)
    Image(
        bitmap.asImageBitmap(),
        contentDescription = file.name,
        modifier = Modifier.fillMaxWidth().heightIn(max = 440.dp).clip(RoundedCornerShape(22.dp)),
        contentScale = ContentScale.Fit,
    )
}

private fun time(millis: Int) = "%d:%02d".format(millis / 60_000, millis / 1000 % 60)

@Composable
private fun MediaPreview(file: File, video: Boolean) {
    val player = remember(file) {
        val created = MediaPlayer()
        runCatching {
            created.setDataSource(file.path)
            created.prepare()
        }.map { created }.onFailure { created.release() }.getOrNull()
    }
    if (player == null || (video && player.videoHeight == 0)) return NoPreview(file)

    var playing by remember { mutableStateOf(false) }
    var position by remember { mutableIntStateOf(0) }
    val lifecycle = LocalLifecycleOwner.current
    DisposableEffect(player) {
        player.setOnCompletionListener { playing = false }
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_STOP && playing) {
                player.pause()
                playing = false
            }
        }
        lifecycle.lifecycle.addObserver(observer)
        onDispose {
            lifecycle.lifecycle.removeObserver(observer)
            player.release()
        }
    }
    LaunchedEffect(playing) {
        while (playing) {
            position = player.currentPosition
            delay(250)
        }
    }

    if (video) {
        Picture(player)
    } else {
        Box(
            Modifier.fillMaxWidth().height(200.dp).clip(RoundedCornerShape(26.dp)).background(ButtonBrush),
            Alignment.Center,
        ) { Symbol(Glyphs.music, size = 76.dp, color = Color.White) }
    }
    val length = player.duration.coerceAtLeast(1)
    Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
        // As high as the slider, so level with it.
        Box(
            Modifier.size(48.dp).bounce {
                if (playing) player.pause() else player.start()
                playing = !playing
            },
            Alignment.Center,
        ) {
            Icon(
                if (playing) Glyphs.pause else Glyphs.play,
                if (playing) "Pause" else "Play",
                Modifier.size(28.dp),
                tint = LocalPalette.current.text,
            )
        }
        Column(Modifier.weight(1f)) {
            Slider(
                value = position.coerceIn(0, length).toFloat(),
                onValueChange = {
                    position = it.toInt()
                    player.seekTo(position)
                },
                valueRange = 0f..length.toFloat(),
                colors = SliderDefaults.colors(
                    thumbColor = LocalPalette.current.accent,
                    activeTrackColor = LocalPalette.current.accent,
                ),
            )
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                Note(time(position))
                Note(time(length))
            }
        }
    }
}

/** What a video [player] shows, in its own shape. */
@Composable
private fun Picture(player: MediaPlayer) {
    val ratio = player.videoWidth.toFloat() / player.videoHeight
    Box(Modifier.fillMaxWidth().heightIn(max = 380.dp), Alignment.Center) {
        AndroidView(
            factory = { context ->
                TextureView(context).apply {
                    surfaceTextureListener = object : TextureView.SurfaceTextureListener {
                        override fun onSurfaceTextureAvailable(texture: SurfaceTexture, width: Int, height: Int) {
                            // The player may already be released while the sheet slides away.
                            runCatching {
                                player.setSurface(Surface(texture))
                                // Shows the first frame before playing.
                                if (!player.isPlaying) player.seekTo(player.currentPosition)
                            }
                        }

                        override fun onSurfaceTextureSizeChanged(texture: SurfaceTexture, w: Int, h: Int) = Unit

                        override fun onSurfaceTextureUpdated(texture: SurfaceTexture) = Unit

                        override fun onSurfaceTextureDestroyed(texture: SurfaceTexture): Boolean {
                            runCatching { player.setSurface(null) }
                            return true
                        }
                    }
                }
            },
            modifier = Modifier.aspectRatio(ratio).clip(RoundedCornerShape(22.dp)),
        )
    }
}

/** PdfRenderer draws one page at a time and must not be used after closing. */
private class Pdf(file: File) {
    private val renderer =
        PdfRenderer(ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY))
    private var closed = false
    val pages = renderer.pageCount

    @Synchronized
    fun page(index: Int): Bitmap? {
        if (closed) return null
        return renderer.openPage(index).use { page ->
            val width = 1080
            val bitmap = Bitmap.createBitmap(width, width * page.height / page.width, Bitmap.Config.ARGB_8888)
            bitmap.eraseColor(android.graphics.Color.WHITE)
            page.render(bitmap, null, null, PdfRenderer.Page.RENDER_MODE_FOR_DISPLAY)
            bitmap
        }
    }

    @Synchronized
    fun close() {
        closed = true
        renderer.close()
    }
}

@Composable
private fun PdfPreview(file: File) {
    // Encrypted or damaged files cannot be opened.
    val pdf = remember(file) { runCatching { Pdf(file) }.getOrNull() } ?: return NoPreview(file)
    DisposableEffect(pdf) { onDispose { pdf.close() } }
    Note("${count(pdf.pages, "page")} · scroll to read")
    LazyColumn(
        Modifier.fillMaxWidth().height(460.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        items(pdf.pages) { index ->
            val bitmap by produceState<Bitmap?>(null, pdf, index) {
                value = withContext(Dispatchers.IO) { runCatching { pdf.page(index) }.getOrNull() }
            }
            val page = bitmap
            if (page == null) {
                Box(Modifier.fillMaxWidth().height(300.dp).background(Color.White), Alignment.Center) {
                    InfinitySpinner(44.dp)
                }
            } else {
                Image(
                    page.asImageBitmap(),
                    contentDescription = "Page ${index + 1}",
                    modifier = Modifier.fillMaxWidth(),
                    contentScale = ContentScale.FillWidth,
                )
            }
            Note("${index + 1} / ${pdf.pages}")
        }
    }
}
