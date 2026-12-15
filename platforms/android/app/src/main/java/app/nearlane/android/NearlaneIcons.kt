package app.nearlane.android

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp

enum class SendCategoryIcon { FILE, FOLDER, MEDIA, TEXT, CLIPBOARD }

enum class NearlaneIconKind {
    TAB_NEARBY, TAB_INBOX, TAB_SETTINGS,
    LAPTOP, PHONE, SHIELD, COPY, CHECK, REFRESH, KEYPAD, CLOSE, SHARE,
    CHEVRON, CHEVRON_DOWN, WIFI, PLUS, SEND_ARROW, QR, LINK, APK
}

/** Canonical Near Dock 17-anchor C1-tangent bridge emblem. */
@Composable
fun NearDockLogoMark(
    tint: Color,
    modifier: Modifier = Modifier,
    description: String? = null
) {
    Canvas(
        modifier = if (description != null) {
            modifier.semantics { contentDescription = description }
        } else {
            modifier
        }
    ) {
        val s = minOf(size.width, size.height) / 256f
        val ox = (size.width - 256f * s) / 2f
        val oy = (size.height - 256f * s) / 2f
        fun px(x: Float) = ox + x * s
        fun py(y: Float) = oy + y * s
        fun arcRect(cx: Float, cy: Float, r: Float) = Rect(
            left = px(cx - r), top = py(cy - r),
            right = px(cx + r), bottom = py(cy + r)
        )
        val path = Path().apply {
            moveTo(px(46f), py(124f))
            lineTo(px(98f), py(124f))
            arcTo(arcRect(98f, 98f, 26f), 90f, -90f, false)
            lineTo(px(124f), py(46f))
            arcTo(arcRect(144f, 46f, 20f), 180f, 90f, false)
            lineTo(px(210f), py(26f))
            arcTo(arcRect(210f, 46f, 20f), 270f, 90f, false)
            lineTo(px(230f), py(112f))
            arcTo(arcRect(210f, 112f, 20f), 0f, 90f, false)
            lineTo(px(158f), py(132f))
            arcTo(arcRect(158f, 158f, 26f), 270f, -90f, false)
            lineTo(px(132f), py(210f))
            arcTo(arcRect(112f, 210f, 20f), 0f, 90f, false)
            lineTo(px(46f), py(230f))
            arcTo(arcRect(46f, 210f, 20f), 90f, 90f, false)
            lineTo(px(26f), py(144f))
            arcTo(arcRect(46f, 144f, 20f), 180f, 90f, false)
            close()
        }
        drawPath(path, color = tint)
    }
}

@Composable
fun CategoryVectorIcon(
    kind: SendCategoryIcon,
    tint: Color,
    sizeDp: Dp = 22.dp,
    description: String? = null
) {
    val mod = Modifier.size(sizeDp).let { m ->
        if (description != null) m.semantics { contentDescription = description } else m
    }
    Canvas(modifier = mod) {
        val w = size.width
        val h = size.height
        val stroke = Stroke(width = w * 0.088f, cap = StrokeCap.Round, join = StrokeJoin.Round)
        when (kind) {
            SendCategoryIcon.FILE -> {
                val p = Path().apply {
                    moveTo(w * 0.22f, h * 0.12f)
                    lineTo(w * 0.58f, h * 0.12f)
                    lineTo(w * 0.78f, h * 0.32f)
                    lineTo(w * 0.78f, h * 0.88f)
                    lineTo(w * 0.22f, h * 0.88f)
                    close()
                }
                drawPath(p, color = tint, style = stroke)
                drawLine(tint, Offset(w * 0.58f, h * 0.12f), Offset(w * 0.58f, h * 0.32f), stroke.width, StrokeCap.Round)
                drawLine(tint, Offset(w * 0.58f, h * 0.32f), Offset(w * 0.78f, h * 0.32f), stroke.width, StrokeCap.Round)
            }
            SendCategoryIcon.FOLDER -> {
                val p = Path().apply {
                    moveTo(w * 0.12f, h * 0.24f)
                    lineTo(w * 0.42f, h * 0.24f)
                    lineTo(w * 0.52f, h * 0.34f)
                    lineTo(w * 0.88f, h * 0.34f)
                    lineTo(w * 0.88f, h * 0.82f)
                    lineTo(w * 0.12f, h * 0.82f)
                    close()
                }
                drawPath(p, color = tint, style = stroke)
            }
            SendCategoryIcon.MEDIA -> {
                drawRoundRect(
                    color = tint,
                    topLeft = Offset(w * 0.12f, h * 0.18f),
                    size = Size(w * 0.76f, h * 0.64f),
                    cornerRadius = CornerRadius(w * 0.12f, w * 0.12f),
                    style = stroke
                )
                drawCircle(color = tint, radius = w * 0.075f, center = Offset(w * 0.34f, h * 0.38f))
                val m = Path().apply {
                    moveTo(w * 0.18f, h * 0.74f)
                    lineTo(w * 0.44f, h * 0.52f)
                    lineTo(w * 0.58f, h * 0.64f)
                    lineTo(w * 0.72f, h * 0.48f)
                    lineTo(w * 0.84f, h * 0.74f)
                }
                drawPath(m, color = tint, style = stroke)
            }
            SendCategoryIcon.TEXT -> {
                drawLine(tint, Offset(w * 0.16f, h * 0.28f), Offset(w * 0.84f, h * 0.28f), stroke.width, StrokeCap.Round)
                drawLine(tint, Offset(w * 0.16f, h * 0.50f), Offset(w * 0.84f, h * 0.50f), stroke.width, StrokeCap.Round)
                drawLine(tint, Offset(w * 0.16f, h * 0.72f), Offset(w * 0.56f, h * 0.72f), stroke.width, StrokeCap.Round)
            }
            SendCategoryIcon.CLIPBOARD -> {
                drawRoundRect(
                    color = tint,
                    topLeft = Offset(w * 0.20f, h * 0.22f),
                    size = Size(w * 0.60f, h * 0.68f),
                    cornerRadius = CornerRadius(w * 0.09f, w * 0.09f),
                    style = stroke
                )
                drawRoundRect(
                    color = tint,
                    topLeft = Offset(w * 0.34f, h * 0.12f),
                    size = Size(w * 0.32f, h * 0.16f),
                    cornerRadius = CornerRadius(w * 0.06f, w * 0.06f),
                    style = stroke
                )
            }
        }
    }
}

@Composable
fun NearlaneIcon(
    kind: NearlaneIconKind,
    tint: Color,
    sizeDp: Dp = 20.dp,
    description: String? = null
) {
    val mod = Modifier.size(sizeDp).let { m ->
        if (description != null) m.semantics { contentDescription = description } else m
    }
    Canvas(modifier = mod) {
        val w = size.width
        val h = size.height
        val stroke = Stroke(width = w * 0.09f, cap = StrokeCap.Round, join = StrokeJoin.Round)
        when (kind) {
            NearlaneIconKind.TAB_NEARBY -> {
                // Concentric radar arcs + center node
                drawArc(tint, 215f, 110f, false, Offset(w * 0.12f, h * 0.16f), Size(w * 0.76f, h * 0.76f), style = stroke)
                drawArc(tint, 215f, 110f, false, Offset(w * 0.28f, h * 0.32f), Size(w * 0.44f, h * 0.44f), style = stroke)
                drawCircle(tint, w * 0.10f, Offset(w * 0.50f, h * 0.64f))
            }
            NearlaneIconKind.TAB_INBOX -> {
                val tray = Path().apply {
                    moveTo(w * 0.16f, h * 0.56f)
                    lineTo(w * 0.34f, h * 0.56f)
                    lineTo(w * 0.40f, h * 0.66f)
                    lineTo(w * 0.60f, h * 0.66f)
                    lineTo(w * 0.66f, h * 0.56f)
                    lineTo(w * 0.84f, h * 0.56f)
                    lineTo(w * 0.84f, h * 0.82f)
                    lineTo(w * 0.16f, h * 0.82f)
                    close()
                }
                drawPath(tray, tint, style = stroke)
                drawLine(tint, Offset(w * 0.50f, h * 0.16f), Offset(w * 0.50f, h * 0.50f), stroke.width, StrokeCap.Round)
                val tip = Path().apply {
                    moveTo(w * 0.34f, h * 0.36f)
                    lineTo(w * 0.50f, h * 0.52f)
                    lineTo(w * 0.66f, h * 0.36f)
                }
                drawPath(tip, tint, style = stroke)
            }
            NearlaneIconKind.TAB_SETTINGS -> {
                drawLine(tint, Offset(w * 0.16f, h * 0.28f), Offset(w * 0.84f, h * 0.28f), stroke.width, StrokeCap.Round)
                drawCircle(tint, w * 0.10f, Offset(w * 0.36f, h * 0.28f))
                drawLine(tint, Offset(w * 0.16f, h * 0.52f), Offset(w * 0.84f, h * 0.52f), stroke.width, StrokeCap.Round)
                drawCircle(tint, w * 0.10f, Offset(w * 0.66f, h * 0.52f))
                drawLine(tint, Offset(w * 0.16f, h * 0.76f), Offset(w * 0.84f, h * 0.76f), stroke.width, StrokeCap.Round)
                drawCircle(tint, w * 0.10f, Offset(w * 0.42f, h * 0.76f))
            }
            NearlaneIconKind.LAPTOP -> {
                drawRoundRect(tint, Offset(w * 0.18f, h * 0.20f), Size(w * 0.64f, h * 0.46f), CornerRadius(w * 0.08f), style = stroke)
                drawLine(tint, Offset(w * 0.10f, h * 0.76f), Offset(w * 0.90f, h * 0.76f), stroke.width, StrokeCap.Round)
            }
            NearlaneIconKind.PHONE -> {
                drawRoundRect(tint, Offset(w * 0.28f, h * 0.12f), Size(w * 0.44f, h * 0.76f), CornerRadius(w * 0.10f), style = stroke)
                drawLine(tint, Offset(w * 0.44f, h * 0.76f), Offset(w * 0.56f, h * 0.76f), stroke.width, StrokeCap.Round)
            }
            NearlaneIconKind.SHIELD -> {
                val p = Path().apply {
                    moveTo(w * 0.50f, h * 0.14f)
                    lineTo(w * 0.82f, h * 0.26f)
                    lineTo(w * 0.82f, h * 0.54f)
                    quadraticTo(w * 0.82f, h * 0.76f, w * 0.50f, h * 0.88f)
                    quadraticTo(w * 0.18f, h * 0.76f, w * 0.18f, h * 0.54f)
                    lineTo(w * 0.18f, h * 0.26f)
                    close()
                }
                drawPath(p, tint, style = stroke)
                val ck = Path().apply {
                    moveTo(w * 0.36f, h * 0.52f)
                    lineTo(w * 0.46f, h * 0.62f)
                    lineTo(w * 0.66f, h * 0.40f)
                }
                drawPath(ck, tint, style = stroke)
            }
            NearlaneIconKind.COPY -> {
                drawRoundRect(tint, Offset(w * 0.34f, h * 0.30f), Size(w * 0.48f, h * 0.54f), CornerRadius(w * 0.08f), style = stroke)
                val back = Path().apply {
                    moveTo(w * 0.66f, h * 0.30f)
                    lineTo(w * 0.66f, h * 0.16f)
                    lineTo(w * 0.20f, h * 0.16f)
                    lineTo(w * 0.20f, h * 0.68f)
                    lineTo(w * 0.34f, h * 0.68f)
                }
                drawPath(back, tint, style = stroke)
            }
            NearlaneIconKind.CHECK -> {
                val p = Path().apply {
                    moveTo(w * 0.22f, h * 0.52f)
                    lineTo(w * 0.42f, h * 0.72f)
                    lineTo(w * 0.80f, h * 0.30f)
                }
                drawPath(p, tint, style = stroke)
            }
            NearlaneIconKind.REFRESH -> {
                drawArc(tint, startAngle = 35f, sweepAngle = 290f, useCenter = false, topLeft = Offset(w * 0.18f, h * 0.18f), size = Size(w * 0.64f, h * 0.64f), style = stroke)
                val tip = Path().apply {
                    moveTo(w * 0.72f, h * 0.14f)
                    lineTo(w * 0.84f, h * 0.30f)
                    lineTo(w * 0.64f, h * 0.32f)
                }
                drawPath(tip, tint, style = stroke)
            }
            NearlaneIconKind.KEYPAD -> {
                drawRoundRect(tint, Offset(w * 0.14f, h * 0.22f), Size(w * 0.72f, h * 0.56f), CornerRadius(w * 0.10f), style = stroke)
                drawLine(tint, Offset(w * 0.30f, h * 0.44f), Offset(w * 0.70f, h * 0.44f), stroke.width, StrokeCap.Round)
                drawLine(tint, Offset(w * 0.30f, h * 0.60f), Offset(w * 0.54f, h * 0.60f), stroke.width, StrokeCap.Round)
            }
            NearlaneIconKind.CLOSE -> {
                drawLine(tint, Offset(w * 0.26f, h * 0.26f), Offset(w * 0.74f, h * 0.74f), stroke.width, StrokeCap.Round)
                drawLine(tint, Offset(w * 0.74f, h * 0.26f), Offset(w * 0.26f, h * 0.74f), stroke.width, StrokeCap.Round)
            }
            NearlaneIconKind.SHARE -> {
                drawLine(tint, Offset(w * 0.5f, h * 0.62f), Offset(w * 0.5f, h * 0.18f), stroke.width, StrokeCap.Round)
                val up = Path().apply {
                    moveTo(w * 0.32f, h * 0.36f)
                    lineTo(w * 0.50f, h * 0.18f)
                    lineTo(w * 0.68f, h * 0.36f)
                }
                drawPath(up, tint, style = stroke)
                val box = Path().apply {
                    moveTo(w * 0.20f, h * 0.52f)
                    lineTo(w * 0.20f, h * 0.82f)
                    lineTo(w * 0.80f, h * 0.82f)
                    lineTo(w * 0.80f, h * 0.52f)
                }
                drawPath(box, tint, style = stroke)
            }
            NearlaneIconKind.CHEVRON -> {
                val p = Path().apply {
                    moveTo(w * 0.36f, h * 0.24f)
                    lineTo(w * 0.64f, h * 0.50f)
                    lineTo(w * 0.36f, h * 0.76f)
                }
                drawPath(p, tint, style = stroke)
            }
            NearlaneIconKind.CHEVRON_DOWN -> {
                val p = Path().apply {
                    moveTo(w * 0.26f, h * 0.38f)
                    lineTo(w * 0.50f, h * 0.64f)
                    lineTo(w * 0.74f, h * 0.38f)
                }
                drawPath(p, tint, style = stroke)
            }
            NearlaneIconKind.WIFI -> {
                drawArc(tint, 225f, 90f, false, Offset(w * 0.14f, h * 0.26f), Size(w * 0.72f, h * 0.72f), style = stroke)
                drawArc(tint, 225f, 90f, false, Offset(w * 0.28f, h * 0.42f), Size(w * 0.44f, h * 0.44f), style = stroke)
                drawCircle(tint, w * 0.06f, Offset(w * 0.50f, h * 0.74f))
            }
            NearlaneIconKind.PLUS -> {
                drawLine(tint, Offset(w * 0.50f, h * 0.20f), Offset(w * 0.50f, h * 0.80f), stroke.width, StrokeCap.Round)
                drawLine(tint, Offset(w * 0.20f, h * 0.50f), Offset(w * 0.80f, h * 0.50f), stroke.width, StrokeCap.Round)
            }
            NearlaneIconKind.SEND_ARROW -> {
                val p = Path().apply {
                    moveTo(w * 0.14f, h * 0.46f)
                    lineTo(w * 0.86f, h * 0.16f)
                    lineTo(w * 0.58f, h * 0.86f)
                    lineTo(w * 0.46f, h * 0.54f)
                    close()
                }
                drawPath(p, tint, style = stroke)
            }
            NearlaneIconKind.QR -> {
                drawRoundRect(tint, Offset(w * 0.16f, h * 0.16f), Size(w * 0.26f, h * 0.26f), CornerRadius(w * 0.04f), style = stroke)
                drawRoundRect(tint, Offset(w * 0.58f, h * 0.16f), Size(w * 0.26f, h * 0.26f), CornerRadius(w * 0.04f), style = stroke)
                drawRoundRect(tint, Offset(w * 0.16f, h * 0.58f), Size(w * 0.26f, h * 0.26f), CornerRadius(w * 0.04f), style = stroke)
                drawCircle(tint, w * 0.06f, Offset(w * 0.64f, h * 0.64f))
                drawCircle(tint, w * 0.06f, Offset(w * 0.80f, h * 0.80f))
            }
            NearlaneIconKind.LINK -> {
                drawRoundRect(tint, Offset(w * 0.14f, h * 0.36f), Size(w * 0.40f, h * 0.28f), CornerRadius(w * 0.14f), style = stroke)
                drawRoundRect(tint, Offset(w * 0.46f, h * 0.36f), Size(w * 0.40f, h * 0.28f), CornerRadius(w * 0.14f), style = stroke)
            }
            NearlaneIconKind.APK -> {
                drawRoundRect(tint, Offset(w * 0.18f, h * 0.18f), Size(w * 0.64f, h * 0.64f), CornerRadius(w * 0.14f), style = stroke)
                drawLine(tint, Offset(w * 0.50f, h * 0.34f), Offset(w * 0.50f, h * 0.64f), stroke.width, StrokeCap.Round)
                val arrow = Path().apply {
                    moveTo(w * 0.36f, h * 0.52f)
                    lineTo(w * 0.50f, h * 0.66f)
                    lineTo(w * 0.64f, h * 0.52f)
                }
                drawPath(arrow, tint, style = stroke)
            }
        }
    }
}
