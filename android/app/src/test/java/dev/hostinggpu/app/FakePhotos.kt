package dev.hostinggpu.app

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.LinearGradient
import android.graphics.Paint
import android.graphics.RectF
import android.graphics.Shader
import coil3.ImageLoader
import coil3.SingletonImageLoader
import coil3.asImage
import coil3.test.FakeImageLoaderEngine
import kotlinx.coroutines.Dispatchers
import org.robolectric.RuntimeEnvironment

/** Serves a drawn portrait for each fixture photo URL, so screenshots never touch the network and render the same every run. */
object FakePhotos {
    fun install() {
        val context = RuntimeEnvironment.getApplication()
        val engine = FakeImageLoaderEngine.Builder()
            .intercept(Fixtures.photo("dhruv"), portrait(0xFF5B8DEF.toInt(), 0xFF2B3A67.toInt()).asImage())
            .intercept(Fixtures.photo("alex"), portrait(0xFFF2A65A.toInt(), 0xFF7A3E1D.toInt()).asImage())
            .build()
        SingletonImageLoader.setUnsafe(
            ImageLoader.Builder(context)
                .components { add(engine) }
                .coroutineContext(Dispatchers.Unconfined)
                .build(),
        )
    }

    private fun portrait(top: Int, bottom: Int): Bitmap {
        val size = 128f
        val bitmap = Bitmap.createBitmap(size.toInt(), size.toInt(), Bitmap.Config.ARGB_8888)
        val canvas = Canvas(bitmap)
        val backdrop = Paint().apply { shader = LinearGradient(0f, 0f, 0f, size, top, bottom, Shader.TileMode.CLAMP) }
        canvas.drawRect(0f, 0f, size, size, backdrop)
        val figure = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = Color.argb(225, 255, 244, 232) }
        canvas.drawCircle(size / 2, size * 0.40f, size * 0.19f, figure)
        canvas.drawOval(RectF(size * 0.18f, size * 0.66f, size * 0.82f, size * 1.25f), figure)
        return bitmap
    }
}
