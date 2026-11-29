// Magnitor Remote's native module on Android: `mac-window`, an app's window on the Mac, live. It is
// modules/apple/MacWindow.swift's twin, speaking the same stream (Magnitor's data/src/screen.rs has
// its format and why it is sealed), with Android's own crypto in place of CryptoKit.
//
// The view makes a P-256 key of its own and says so once bound: `message("key <base64url>")`, the
// key's SEC1 bytes. The private half stays here. app.ts signs a request that names it (the
// Contract's `windowTicket`) and hands back `origin`, `path` and `auth`; the view opens it on a
// thread of its own, and a new ticket opens again. The Mac answers with its own key; both derive
// one AES-GCM key by HKDF-SHA256 of their ECDH secret, and every record after the head is opened
// with it, in order.
//
// What the view tells the Contract, by `message`: `key …`; `live` at the first frame; `stale` when
// the Mac's session ended; `error <why>` when the Mac refused or couldn't be reached; `end <why>`
// when the Mac ended it; `closed` when the connection dropped.
//
// The picture is also the Mac's mouse and keyboard, as MacWindow.swift's is, saying the same
// `input …` words (app.ts's `screenInput`): a tap clicks, a two-finger tap right-clicks, a finger
// held still then moved drags (held and let go: a right-click), a finger that moves at once
// scrolls; a pinch zooms the picture and two fingers pan it, here only. The prop `keyboard` ("1")
// shows the keyboard, whose typing is `input text …` and `input key delete`; `keyboard off` when
// Back puts it away.
package exact.app

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Color
import android.graphics.Matrix
import android.graphics.RectF
import android.text.InputType
import android.view.GestureDetector
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.ScaleGestureDetector
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager
import android.os.Handler
import android.os.Looper
import android.util.Base64
import android.view.View
import android.view.ViewGroup
import android.widget.FrameLayout
import android.widget.ImageView
import dev.exact.canvas.NativeModule
import dev.exact.canvas.NativeModules
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.EOFException
import java.math.BigInteger
import java.net.InetSocketAddress
import java.net.Socket
import java.net.URI
import java.security.KeyFactory
import java.security.KeyPair
import java.security.KeyPairGenerator
import java.security.interfaces.ECPublicKey
import java.security.spec.ECGenParameterSpec
import java.security.spec.ECPoint
import java.security.spec.ECPublicKeySpec
import javax.crypto.Cipher
import javax.crypto.KeyAgreement
import javax.crypto.Mac
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec

class Modules : NativeModules {
    override val modules: Map<String, NativeModule> = mapOf("mac-window" to MacWindowModule())
}

class MacWindowModule : NativeModule {
    override fun create(context: Context, props: JSONObject): View = MacWindowView(context)
    override fun events(view: View, emit: (String, String) -> Unit) = (view as MacWindowView).bind(emit)
    override fun update(view: View, props: JSONObject) = (view as MacWindowView).update(props)
    override fun destroy(view: View) = (view as MacWindowView).close()
}

/** screen.rs's record kinds and key derivation's salt. */
private const val INFO = 1
private const val FRAME = 2
private const val ALIVE = 3
private const val END = 4
private const val CONTENT_TYPE = "application/x-magnitor-window"
private val SALT = "magnitor-window-v1".toByteArray()

private fun base64url(b: ByteArray): String = Base64.encodeToString(b, Base64.URL_SAFE or Base64.NO_PADDING or Base64.NO_WRAP)
private fun unbase64url(s: String): ByteArray? = try { Base64.decode(s, Base64.URL_SAFE or Base64.NO_PADDING or Base64.NO_WRAP) } catch (e: IllegalArgumentException) { null }

/** A coordinate as SEC1 writes it: 32 bytes, big-endian. */
private fun fixed(n: BigInteger): ByteArray {
    val b = n.toByteArray()
    return when {
        b.size == 32 -> b
        b.size > 32 -> b.copyOfRange(b.size - 32, b.size)
        else -> ByteArray(32 - b.size) + b
    }
}

/** HKDF-SHA256 (RFC 5869) for one block: screen.rs's `derive`, and CryptoKit's. */
private fun hkdf(secret: ByteArray, info: ByteArray): ByteArray {
    val mac = Mac.getInstance("HmacSHA256")
    mac.init(SecretKeySpec(SALT, "HmacSHA256"))
    val prk = mac.doFinal(secret)
    mac.init(SecretKeySpec(prk, "HmacSHA256"))
    return mac.doFinal(info + byteArrayOf(1)).copyOf(32)
}

/** The window's picture, fitted to the box, black around it, zoomed and panned by `shown`. */
class MacWindowView(context: Context) : FrameLayout(context) {
    private val main = Handler(Looper.getMainLooper())
    private val picture = ImageView(context).apply {
        scaleType = ImageView.ScaleType.MATRIX
        setBackgroundColor(Color.BLACK)
    }
    private val keys = KeyCatcher(context, this)
    private var bitmapSize = 0 to 0
    /** The picture's zoom (1 fits it) and where it is, over the fit. */
    private var zoom = 1f
    private var panX = 0f
    private var panY = 0f
    private val shown = Matrix()
    private val density = context.resources.displayMetrics.density
    private val pair: KeyPair = KeyPairGenerator.getInstance("EC").run {
        initialize(ECGenParameterSpec("secp256r1"))
        generateKeyPair()
    }
    private val public: ByteArray = (pair.public as ECPublicKey).w.let { byteArrayOf(4) + fixed(it.affineX) + fixed(it.affineY) }
    private var emit: ((String, String) -> Unit)? = null
    private var ticket = ""
    private var link: Link? = null

    init {
        setBackgroundColor(Color.BLACK)
        addView(picture, LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT))
        addView(keys, LayoutParams(1, 1))
    }

    fun bind(emit: (String, String) -> Unit) {
        this.emit = emit
        emit("message", "key ${base64url(public)}")
    }

    /** Said on the main thread, to the binding current then. */
    internal fun say(message: String) = main.post { emit?.invoke("message", message) }

    internal fun show(bitmap: Bitmap) = main.post {
        val size = bitmap.width to bitmap.height
        picture.setImageBitmap(bitmap)
        if (size != bitmapSize) {
            bitmapSize = size
            zoom = 1f; panX = 0f; panY = 0f
        }
        place()
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        super.onSizeChanged(w, h, oldw, oldh)
        place()
    }

    /** The fit's scale: the whole picture in the box. */
    private fun fit(): Float {
        val (bw, bh) = bitmapSize
        if (bw <= 0 || bh <= 0 || width <= 0 || height <= 0) return 1f
        return minOf(width.toFloat() / bw, height.toFloat() / bh)
    }

    /** The picture's matrix from `zoom` and the pan, kept so the picture never leaves a gap it
     * could fill, and centred where it is smaller than the box. */
    private fun place() {
        val (bw, bh) = bitmapSize
        if (bw <= 0 || bh <= 0 || width <= 0 || height <= 0) return
        zoom = zoom.coerceIn(1f, 5f)
        val k = fit() * zoom
        val w = bw * k
        val h = bh * k
        panX = if (w <= width) (width - w) / 2 else panX.coerceIn(width - w, 0f)
        panY = if (h <= height) (height - h) / 2 else panY.coerceIn(height - h, 0f)
        shown.reset()
        shown.postScale(k, k)
        shown.postTranslate(panX, panY)
        picture.imageMatrix = shown
    }

    /** A point on the view, as fractions of the picture ("fx fy"). */
    private fun spot(x: Float, y: Float): String {
        val (bw, bh) = bitmapSize
        val k = fit() * zoom
        if (bw <= 0 || bh <= 0) return "0.5 0.5"
        val fx = ((x - panX) / k / bw).coerceIn(0f, 1f)
        val fy = ((y - panY) / k / bh).coerceIn(0f, 1f)
        return String.format(java.util.Locale.US, "%.4f %.4f", fx, fy)
    }

    private fun input(text: String) = emit?.invoke("message", "input $text")

    // The fingers: one is the Mac's, two are the picture's (pinch, pan) unless they tap.
    private var held: Pair<Float, Float>? = null
    private var dragging = false
    private var twoAt = 0L
    private var twoMoved = false
    private var twoTravel = 0f
    private var mid: Pair<Float, Float>? = null
    private var multi = false

    private val scaler = ScaleGestureDetector(context, object : ScaleGestureDetector.SimpleOnScaleGestureListener() {
        override fun onScale(d: ScaleGestureDetector): Boolean {
            val before = zoom
            zoom = (zoom * d.scaleFactor).coerceIn(1f, 5f)
            val r = zoom / before
            panX = d.focusX - (d.focusX - panX) * r
            panY = d.focusY - (d.focusY - panY) * r
            if (kotlin.math.abs(d.scaleFactor - 1f) > 0.01f) twoMoved = true
            place()
            return true
        }
    })

    private val gestures = GestureDetector(context, object : GestureDetector.SimpleOnGestureListener() {
        override fun onDown(e: MotionEvent) = true
        override fun onSingleTapUp(e: MotionEvent): Boolean {
            if (bitmapSize.first > 0 && !multi) input("tap ${spot(e.x, e.y)}")
            return true
        }
        override fun onScroll(e1: MotionEvent?, e2: MotionEvent, dx: Float, dy: Float): Boolean {
            if (multi || held != null || e2.pointerCount > 1 || bitmapSize.first <= 0) return false
            // The view's pixels to the frame's (near the Mac's points), over app.ts's `SCROLL`.
            val k = 1f / (fit() * zoom) / 1.6f
            input(String.format(java.util.Locale.US, "scroll %.1f %.1f", -dx * k, -dy * k))
            return true
        }
        override fun onLongPress(e: MotionEvent) {
            if (multi || bitmapSize.first <= 0) return
            held = e.x to e.y
            dragging = false
            performHapticFeedback(android.view.HapticFeedbackConstants.LONG_PRESS)
        }
    })

    override fun onInterceptTouchEvent(e: MotionEvent) = true

    override fun onTouchEvent(e: MotionEvent): Boolean {
        scaler.onTouchEvent(e)
        gestures.onTouchEvent(e)
        when (e.actionMasked) {
            MotionEvent.ACTION_DOWN -> { multi = false; held = null; dragging = false }
            MotionEvent.ACTION_POINTER_DOWN -> {
                if (!multi) { twoAt = e.eventTime; twoMoved = false; twoTravel = 0f }
                multi = true
                // A hold that a second finger joins is let go.
                if (dragging) held?.let { input("up ${spot(it.first, it.second)}") }
                held = null; dragging = false
                mid = midpoint(e)
            }
            MotionEvent.ACTION_MOVE -> {
                if (multi && e.pointerCount >= 2) {
                    val m = midpoint(e)
                    mid?.let { (x, y) ->
                        val dx = m.first - x
                        val dy = m.second - y
                        twoTravel += kotlin.math.abs(dx) + kotlin.math.abs(dy)
                        if (twoTravel > 10 * density) twoMoved = true
                        panX += dx; panY += dy
                        place()
                    }
                    mid = m
                } else held?.let { (x, y) ->
                    if (!dragging && kotlin.math.hypot((e.x - x).toDouble(), (e.y - y).toDouble()) > 8 * density) {
                        dragging = true
                        input("down ${spot(x, y)}")
                    }
                    if (dragging) input("drag ${spot(e.x, e.y)}")
                }
            }
            MotionEvent.ACTION_POINTER_UP -> {
                // Both fingers down briefly, barely moving: a right-click between them.
                if (e.pointerCount == 2 && !twoMoved && e.eventTime - twoAt < 300 && bitmapSize.first > 0) {
                    val m = midpoint(e)
                    performHapticFeedback(android.view.HapticFeedbackConstants.VIRTUAL_KEY)
                    input("right ${spot(m.first, m.second)}")
                    twoMoved = true
                }
                mid = null
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                held?.let { (x, y) ->
                    if (dragging) input("up ${spot(e.x, e.y)}")
                    else if (e.actionMasked == MotionEvent.ACTION_UP) input("right ${spot(x, y)}")
                }
                held = null; dragging = false; mid = null
            }
        }
        return true
    }

    private fun midpoint(e: MotionEvent): Pair<Float, Float> {
        val n = minOf(e.pointerCount, 2)
        var x = 0f; var y = 0f
        for (i in 0 until n) { x += e.getX(i); y += e.getY(i) }
        return x / n to y / n
    }

    // The keyboard: typing goes to the Mac, never into a field here.
    private var keyboardOn = false

    private fun wantsKeyboard(on: Boolean) {
        if (on == keyboardOn) return
        keyboardOn = on
        val ime = context.getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager
        main.post {
            if (on) {
                keys.requestFocus()
                ime.showSoftInput(keys, InputMethodManager.SHOW_IMPLICIT)
            } else {
                ime.hideSoftInputFromWindow(keys.windowToken, 0)
                keys.clearFocus()
            }
        }
    }

    internal fun typed(text: String) = input("text $text")
    internal fun key(name: String) = input("key $name")
    internal fun keyboardClosed() {
        if (!keyboardOn) return
        keyboardOn = false
        emit?.invoke("message", "keyboard off")
    }

    fun update(props: JSONObject) {
        wantsKeyboard(props.optString("keyboard") == "1")
        val origin = props.optString("origin")
        val path = props.optString("path")
        val auth = props.optString("auth")
        val next = if (origin.isEmpty() || path.isEmpty() || auth.isEmpty()) "" else "$origin $path $auth"
        if (next == ticket) return
        ticket = next
        link?.cancel()
        link = null
        if (next.isEmpty()) return
        val uri = try { URI(origin) } catch (e: Exception) { null }
        val host = uri?.host?.removePrefix("[")?.removeSuffix("]")
        if (uri == null || host == null || uri.port <= 0) {
            say("error The Mac’s address isn’t one this phone can open.")
            return
        }
        val request = "GET $path HTTP/1.1\r\nHost: ${origin.removePrefix("http://")}\r\nAuthorization: $auth\r\nConnection: close\r\n\r\n"
        link = Link(this, host, uri.port, request.toByteArray(), pair, public).also { it.start() }
    }

    fun close() {
        link?.cancel()
        link = null
        wantsKeyboard(false)
        emit = null
    }
}

/** An invisible view the keyboard types into: each character it commits, and Delete and Return,
 * go to the Mac. It holds no text, so the keyboard has nothing to suggest or correct. */
private class KeyCatcher(context: Context, private val owner: MacWindowView) : View(context) {
    init {
        isFocusable = true
        isFocusableInTouchMode = true
    }

    override fun onCheckIsTextEditor() = true

    override fun onCreateInputConnection(info: EditorInfo): InputConnection {
        info.inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
        info.imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI or EditorInfo.IME_FLAG_NO_FULLSCREEN or EditorInfo.IME_ACTION_NONE
        return object : BaseInputConnection(this, false) {
            override fun commitText(text: CharSequence, newCursorPosition: Int): Boolean {
                if (text.isNotEmpty()) owner.typed(text.toString())
                return true
            }
            override fun setComposingText(text: CharSequence, newCursorPosition: Int) = true
            override fun finishComposingText() = true
            override fun deleteSurroundingText(before: Int, after: Int): Boolean {
                repeat(maxOf(before, 1).coerceAtMost(64)) { owner.key("delete") }
                return true
            }
            override fun sendKeyEvent(event: KeyEvent): Boolean {
                if (event.action == KeyEvent.ACTION_DOWN) keyDown(event)
                return true
            }
            override fun performEditorAction(action: Int): Boolean {
                owner.key("return")
                return true
            }
        }
    }

    private fun keyDown(event: KeyEvent): Boolean {
        when (event.keyCode) {
            KeyEvent.KEYCODE_DEL -> owner.key("delete")
            KeyEvent.KEYCODE_FORWARD_DEL -> owner.key("forwarddelete")
            KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER -> owner.key("return")
            KeyEvent.KEYCODE_TAB -> owner.key("tab")
            KeyEvent.KEYCODE_ESCAPE -> owner.key("escape")
            KeyEvent.KEYCODE_DPAD_LEFT -> owner.key("left")
            KeyEvent.KEYCODE_DPAD_RIGHT -> owner.key("right")
            KeyEvent.KEYCODE_DPAD_UP -> owner.key("up")
            KeyEvent.KEYCODE_DPAD_DOWN -> owner.key("down")
            else -> {
                val c = event.unicodeChar
                if (c == 0) return false
                owner.typed(String(Character.toChars(c)))
            }
        }
        return true
    }

    // A hardware keyboard's keys, too.
    override fun onKeyDown(keyCode: Int, event: KeyEvent) = keyDown(event) || super.onKeyDown(keyCode, event)

    // Back with the keyboard up puts it away: say so, so the bar's button lets go.
    override fun onKeyPreIme(keyCode: Int, event: KeyEvent): Boolean {
        if (keyCode == KeyEvent.KEYCODE_BACK && event.action == KeyEvent.ACTION_UP) owner.keyboardClosed()
        return super.onKeyPreIme(keyCode, event)
    }
}

/** One connection to the Mac on a thread of its own: the request sent, the head read, then each
 * record opened in turn. A link cancelled says nothing more. */
private class Link(
    private val view: MacWindowView,
    private val host: String,
    private val port: Int,
    private val request: ByteArray,
    private val pair: KeyPair,
    private val public: ByteArray,
) : Thread("magnitor-window") {
    @Volatile private var cancelled = false
    @Volatile private var socket: Socket? = null
    private var next = 0L
    private var live = false

    fun cancel() {
        cancelled = true
        try { socket?.close() } catch (_: Exception) {}
    }

    private fun say(message: String) {
        if (!cancelled) view.say(message)
    }

    override fun run() {
        try {
            val s = Socket()
            socket = s
            if (cancelled) return s.close()
            s.tcpNoDelay = true
            s.connect(InetSocketAddress(host, port), 6000)
            // The Mac sends a record at least every two seconds; this long without one, it's gone.
            s.soTimeout = 15000
            s.getOutputStream().apply { write(request); flush() }
            val input = DataInputStream(s.getInputStream().buffered(1 shl 16))
            val (status, head) = readHead(input)
            if (status == 200 && head["content-type"] == CONTENT_TYPE) stream(input, head) else refusal(status, head, input)
        } catch (e: EOFException) {
            say("closed")
        } catch (e: Exception) {
            say(if (live) "closed" else "error Make sure your Mac is awake, on the same Wi‑Fi, and sharing in Magnitor’s Settings.")
        } finally {
            try { socket?.close() } catch (_: Exception) {}
        }
    }

    private fun readHead(input: DataInputStream): Pair<Int, Map<String, String>> {
        val bytes = ByteArrayOutputStream()
        var tail = 0
        while (tail != 0x0d0a0d0a) {
            val b = input.read()
            if (b < 0) throw EOFException()
            bytes.write(b)
            tail = (tail shl 8) or b
            if (bytes.size() > 16384) throw EOFException()
        }
        val lines = bytes.toString("UTF-8").split("\r\n")
        val status = lines.firstOrNull()?.split(" ")?.getOrNull(1)?.toIntOrNull() ?: 0
        val head = lines.drop(1).mapNotNull { line ->
            val colon = line.indexOf(':')
            if (colon < 0) null else line.substring(0, colon).lowercase() to line.substring(colon + 1).trim()
        }.toMap()
        return status to head
    }

    private fun stream(input: DataInputStream, head: Map<String, String>) {
        val key = head["x-magnitor-key"]?.let(::unbase64url)?.takeIf { it.size == 65 && it[0] == 4.toByte() }?.let { mac ->
            val params = (pair.public as ECPublicKey).params
            val point = ECPoint(BigInteger(1, mac.copyOfRange(1, 33)), BigInteger(1, mac.copyOfRange(33, 65)))
            val macKey = KeyFactory.getInstance("EC").generatePublic(ECPublicKeySpec(point, params))
            val agreement = KeyAgreement.getInstance("ECDH").apply { init(pair.private); doPhase(macKey, true) }
            SecretKeySpec(hkdf(agreement.generateSecret(), public + mac), "AES")
        } ?: return say("error Your Mac answered in a way this phone can’t read. Update Magnitor on both.")
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        while (!cancelled) {
            val length = input.readInt()
            if (length <= 16 || length > 32 shl 20) return say("error The window’s stream didn’t check out, so it was closed.")
            val sealed = ByteArray(length).also { input.readFully(it) }
            val nonce = ByteArray(12).also { n -> for (i in 0 until 8) n[4 + i] = (next ushr (56 - 8 * i)).toByte() }
            val plain = try {
                cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(128, nonce))
                cipher.doFinal(sealed)
            } catch (e: Exception) {
                return say("error The window’s stream didn’t check out, so it was closed.")
            }
            next += 1
            when (plain[0].toInt()) {
                FRAME -> BitmapFactory.decodeByteArray(plain, 1, plain.size - 1)?.let { bitmap ->
                    if (!live) { live = true; say("live") }
                    if (!cancelled) view.show(bitmap)
                }
                END -> return say("end ${String(plain, 1, plain.size - 1, Charsets.UTF_8)}")
                INFO, ALIVE -> {}
            }
        }
    }

    /** The Mac's JSON answer instead of a stream: why it refused. Its declared length is read, not
     * the connection to its end, which a server may hold open. */
    private fun refusal(status: Int, head: Map<String, String>, input: DataInputStream) {
        val length = head["content-length"]?.toIntOrNull()?.takeIf { it in 0..65536 }
        val body = try { length?.let { ByteArray(it).also(input::readFully) } ?: input.readBytes() } catch (e: Exception) { ByteArray(0) }
        val j = try { JSONObject(String(body, Charsets.UTF_8)) } catch (e: Exception) { JSONObject() }
        val why = j.optString("message").ifEmpty { j.optString("error") }
        say(when {
            status == 401 && j.optString("reason") == "stale" -> "stale"
            status == 401 -> "error This phone is no longer paired with the Mac. Pair it again in Settings."
            status == 403 -> "error Turn on iPhone › Allow Control from iPhone in Magnitor’s Settings on your Mac."
            status == 404 || status == 405 -> "error Update Magnitor on your Mac to see its windows here."
            status == 429 -> "error Your Mac stopped answering this phone after too many failed attempts. Try again in 15 minutes."
            else -> "error ${why.ifEmpty { "Your Mac answered $status." }}"
        })
    }
}
