package dev.winisland.receive

import android.Manifest
import android.app.*
import android.content.*
import android.content.pm.PackageManager
import android.graphics.*
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.Icon
import android.graphics.drawable.RippleDrawable
import android.graphics.drawable.StateListDrawable
import android.content.res.ColorStateList
import android.net.Uri
import android.os.*
import android.text.InputFilter
import android.text.InputType
import android.text.format.DateUtils
import android.text.format.Formatter
import android.view.*
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.widget.*
import kotlin.math.roundToInt
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts
import com.journeyapps.barcodescanner.ScanContract
import com.journeyapps.barcodescanner.ScanOptions

internal val bg = Color.rgb(11,13,16)
internal val panel = Color.rgb(25,29,34)
internal val subtle = Color.rgb(165,174,185)
internal val mint = Color.rgb(149,233,208)
internal val white = Color.rgb(247,249,250)
internal fun Context.dp(v: Int) = (v * resources.displayMetrics.density).roundToInt()

// Start visual feedback on contact even inside a scroll container. Scrolling
// still cancels the child's click through the normal Android touch dispatch.
internal class IslandScroll(context: Context) : ScrollView(context) {
    override fun shouldDelayChildPressedState() = false
}

internal fun View.tapSurface(primary: Boolean = false, fill: Int = if (primary) mint else panel, radius: Int = 16) {
    fun shape(color: Int) = GradientDrawable().apply {
        setColor(color)
        cornerRadius = context.dp(radius).toFloat()
    }
    val face = StateListDrawable().apply {
        addState(intArrayOf(android.R.attr.state_pressed),
            shape(if (primary) Color.rgb(104,195,171) else Color.rgb(49,70,71)))
        addState(intArrayOf(android.R.attr.state_focused),shape(if (primary) white else Color.rgb(44,57,64)))
        addState(intArrayOf(),shape(fill))
    }
    backgroundTintList = null
    background = RippleDrawable(ColorStateList.valueOf(
        if (primary) 0x440B2523 else 0x5495E9D0),face,shape(Color.WHITE))
    stateListAnimator = null
}

internal fun Button.styleAction(primary: Boolean) {
    isAllCaps = false
    textSize = 16f
    setTextColor(if (primary) bg else white)
    typeface = Typeface.create("sans-serif-medium",Typeface.NORMAL)
    tapSurface(primary)
    minHeight = context.dp(54)
    setPadding(context.dp(14),context.dp(10),context.dp(14),context.dp(10))
}

// The island and its two eyes mirror the desktop overlay.
internal class IslandMark @JvmOverloads constructor(context: Context, val ready: Boolean = true) : View(context) {
    private val brush = Paint(Paint.ANTI_ALIAS_FLAG)
    override fun onDraw(canvas: Canvas) {
        val s = minOf(width/310f,height/142f)
        canvas.translate(width/2f,height/2f)
        canvas.scale(s,s)
        val accent = if (ready) mint else Color.rgb(146,159,178)
        for (i in 3 downTo 1) {
            brush.color = accent
            brush.alpha = if (ready) 16 else 10
            val x = 63f + i * 24f
            val y = 27f + i * 13f
            canvas.drawRoundRect(-x,-y,x,y,y,y,brush)
        }
        brush.color = accent
        canvas.drawRoundRect(-67f,-29f,67f,29f,29f,29f,brush)
        brush.color = bg
        for (x in floatArrayOf(-17f,17f)) canvas.drawRoundRect(x-4.5f,-11f,x+4.5f,11f,6f,6f,brush)
    }
}

class MainActivity : ComponentActivity() {
    private val chooseFolder = registerForActivityResult(ActivityResultContracts.OpenDocumentTree()) { tree ->
        if (tree != null) selectFolder(tree)
    }

    private fun selectFolder(tree: Uri?) {
        val app = applicationContext
        kotlin.concurrent.thread(name = "WinIsland folder") {
            val result = runCatching { ReceiveFolder.select(app,tree) }
            runOnUiThread {
                if (!isDestroyed && !isFinishing) {
                    if (result.isFailure) tell("Can't save here. Choose a writable folder on your phone.")
                    else refresh()
                }
            }
        }
    }

    private fun openFolder(folder: ReceiveFolder) {
        runCatching { startActivity(folder.open()) }
            .onFailure { tell("Open " + folder.label + " in your Files app.") }
    }

    private val pick = registerForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris ->
        if (uris.isNotEmpty()) startActivity(Intent(this, ShareActivity::class.java)
            .setAction(Intent.ACTION_SEND_MULTIPLE).setType("*/*")
            .putParcelableArrayListExtra(Intent.EXTRA_STREAM, ArrayList(uris)))
    }
    private val scanner = registerForActivityResult(ScanContract()) { result ->
        val text = result.contents ?: return@registerForActivityResult
        val fingerprint = pairingFingerprint(text)
        if (fingerprint == null) {
            tell("Scan the QR code shown by Pair phone on your PC.")
        } else if (pin.isEmpty()) {
            AlertDialog.Builder(this).setTitle("Pair with this PC?")
                .setMessage("Check the code on your PC before allowing it to send files automatically.\n\n" +
                    fingerprint.take(16).chunked(4).joinToString(" "))
                .setNegativeButton("Cancel", null)
                .setPositiveButton("Pair and receive") { _, _ ->
                    if (pin.isEmpty()) {
                        settings.edit().putString("pin", fingerprint).apply()
                        startReceiver()
                    }
                }.show()
        }
    }

    private var checking = false
    private var pendingRelease: Release? = null
    private val allowInstall = registerForActivityResult(ActivityResultContracts.StartActivityForResult()) {
        val release = pendingRelease
        pendingRelease = null
        if (release != null && packageManager.canRequestPackageInstalls()) install(release)
        else tell("To try again, tap Check for updates.")
    }
    private lateinit var checkButton: Button
    private lateinit var updateBanner: Button
    private fun updateLabel() {
        checkButton.text = when {
            checking -> "Checking for updates…"
            settings.contains("available") -> "Review update " + settings.getString("available", "")
            else -> "Check for updates"
        }
        checkButton.isEnabled = !checking
        val tag = settings.getString("available", null)
        updateBanner.visibility = if (automatic && tag != null) View.VISIBLE else View.GONE
        updateBanner.text = checkButton.text
        updateBanner.isEnabled = !checking
    }

    private var foreground = false
    private var shownUpdate: String? = null
    private var updateDialog: AlertDialog? = null
    private val notificationPermission = registerForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        if (granted && automatic) Updates.schedule(this)
        offerUpdate()
    }

    private fun offerUpdate() {
        val tag = settings.getString("available", null)
        if (shouldPromptForUpdate(tag, automatic, shownUpdate, foreground,
                checking || pendingRelease != null || updateDialog != null) && tag != null) {
            showUpdate(tag)
        }
    }

    private fun showUpdate(tag: String, release: Release? = null) {
        if (!foreground || isFinishing || isDestroyed || updateDialog != null) return
        shownUpdate = tag
        val size = release?.let { " (" + Formatter.formatShortFileSize(this, it.size) + ")" }.orEmpty()
        updateDialog = AlertDialog.Builder(this).setTitle("Update WinIsland?")
            .setMessage("Version $tag is available$size. Your PC will stay paired. Android will ask you to confirm installation.")
            .setNegativeButton("Later", null)
            .setPositiveButton("Update") { _, _ ->
                // Revalidate the cached tag before downloading. Never approve a different release.
                if (release == null) checkUpdates(tag) else install(release)
            }
            .setOnDismissListener { if (updateDialog === it) updateDialog = null }
            .show()
    }

    private fun checkUpdates(approvedTag: String? = null) {
        if (checking) return
        checking = true
        updateLabel()
        Updates.manual(this) { result ->
            if (isFinishing || isDestroyed) return@manual
            checking = false
            updateLabel()
            val release = result.getOrElse {
                tell("Could not check GitHub. Check your connection and try again.")
                return@manual
            }
            if (release == null) {
                tell("WinIsland v" + installed.versionName + " is up to date.")
                return@manual
            }
            if (foreground && release.tag == approvedTag) install(release)
            else showUpdate(release.tag, release)
        }
    }

    private fun install(release: Release) {
        if (checking) return
        checking = true
        updateLabel()
        checkButton.text = "Verifying update…"
        tell("Downloading and verifying " + release.tag)
        Updates.download(this, release) { result ->
            if (isFinishing || isDestroyed) return@download
            checking = false
            updateLabel()
            val installer = result.getOrElse {
                tell("Could not download or verify the APK. Try again later.")
                return@download
            }
            if (receiver.state.phase == Phase.RECEIVING) {
                tell("Finish receiving files, then check for updates again.")
            } else if (!packageManager.canRequestPackageInstalls()) {
                AlertDialog.Builder(this).setTitle("Allow this update")
                    .setMessage("Allow WinIsland to install apps in Android settings, then come back to confirm the update. You can turn this permission off afterward.")
                    .setNegativeButton("Later", null)
                    .setPositiveButton("Settings") { _, _ ->
                        pendingRelease = release
                        runCatching {
                            allowInstall.launch(Intent(android.provider.Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                                Uri.parse("package:" + packageName)))
                        }.onFailure { tell("Open Android settings and allow installation from WinIsland.") }
                    }.show()
            } else {
                runCatching { startActivity(installer) }.onFailure { tell("Android could not open the installer.") }
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        if (intent.action == REVIEW && updateDialog == null) checkUpdates()
    }

    private lateinit var page: LinearLayout
    private val listener = SharedPreferences.OnSharedPreferenceChangeListener { _,key ->
        if (key == "available" || key == "autoUpdates") {
            updateLabel()
            offerUpdate()
        }
        if (key in setOf("pin","alias","time","pc",FOLDER_KEY,"folderError")) refresh()
    }
    // Rebuilding the page removes the touched View. Keep it alive through
    // ACTION_UP, including the click Android posts for a fast tap.
    private var touching = false
    private var refreshPending = false
    private val update = Runnable {
        if (!touching) {
            refreshPending = false
            render()
        }
    }
    private val refresh: () -> Unit = {
        refreshPending = true
        page.removeCallbacks(update)
        if (!touching) page.postDelayed(update,100)
    }

    override fun dispatchTouchEvent(event: MotionEvent): Boolean {
        if (event.actionMasked == MotionEvent.ACTION_DOWN) touching = true
        val handled = super.dispatchTouchEvent(event)
        if (event.actionMasked == MotionEvent.ACTION_UP || event.actionMasked == MotionEvent.ACTION_CANCEL) {
            touching = false
            if (refreshPending) refresh()
        }
        return handled
    }

    @Suppress("DEPRECATION")
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (savedInstanceState == null) {
            val app = applicationContext
            kotlin.concurrent.thread(name = "WinIsland folders") {
                runCatching { ReceiveFolder.clearUnusedGrants(app) }
            }
        }
        if (Build.VERSION.SDK_INT >= 30) window.setDecorFitsSystemWindows(false)
        val scroll = IslandScroll(this).apply {
            isFillViewport = true
            setBackgroundColor(bg)
            if (Build.VERSION.SDK_INT >= 30) setOnApplyWindowInsetsListener { view, insets ->
                val edges = insets.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout() or WindowInsets.Type.ime())
                view.setPadding(edges.left, edges.top, edges.right, edges.bottom)
                insets
            }
        }
        page = column().apply { setPadding(dp(24),dp(22),dp(24),dp(32)) }
        val outer = FrameLayout(this)
        val maxWidth = minOf(dp(540), resources.displayMetrics.widthPixels)
        outer.addView(page,FrameLayout.LayoutParams(maxWidth,-2,Gravity.TOP or Gravity.CENTER_HORIZONTAL))
        scroll.addView(outer)
        setContentView(scroll)
        render()
        if (intent.action == REVIEW && savedInstanceState == null) checkUpdates()
    }

    override fun onStart() {
        super.onStart()
        if (!checking) Updates.schedule(this)
        if (enabled && !receiver.state.active) setReceiving(true)
        receiver.observe(refresh)
        settings.registerOnSharedPreferenceChangeListener(listener)
        if (pin.isNotEmpty()) render() else updateLabel()
    }
    override fun onResume() {
        super.onResume()
        foreground = true
        if (automatic && Build.VERSION.SDK_INT >= 33 && !settings.getBoolean("askedForNotifications", false) &&
            checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            settings.edit().putBoolean("askedForNotifications", true).apply()
            notificationPermission.launch(Manifest.permission.POST_NOTIFICATIONS)
        } else {
            offerUpdate()
        }
    }

    override fun onPause() {
        foreground = false
        super.onPause()
    }

    override fun onStop() {
        shownUpdate = null
        touching = false
        refreshPending = false
        receiver.remove(refresh)
        settings.unregisterOnSharedPreferenceChangeListener(listener)
        page.removeCallbacks(update)
        super.onStop()
    }

    private fun column() = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
    private fun surface(color: Int, radius: Int = 20) = GradientDrawable().apply {
        setColor(color)
        cornerRadius = dp(radius).toFloat()
    }
    private fun LinearLayout.place(v: View, gap: Int = 0, height: Int = -2) {
        addView(v,LinearLayout.LayoutParams(-1,if (height < 0) height else dp(height)).apply { topMargin = dp(gap) })
    }
    private fun LinearLayout.label(value: String, size: Int, color: Int = white, gap: Int = 0,
                                   bold: Boolean = false, center: Boolean = false) = TextView(this@MainActivity).also {
        it.text = value
        it.textSize = size.toFloat()
        it.setTextColor(color)
        it.typeface = Typeface.create(if (bold) "sans-serif-medium" else "sans-serif",Typeface.NORMAL)
        if (center) it.gravity = Gravity.CENTER
        it.setLineSpacing(0f,1.12f)
        place(it,gap)
    }
    private fun LinearLayout.button(title: String, gap: Int = 12, primary: Boolean = false, action: () -> Unit): Button {
        val button = Button(this@MainActivity).apply {
            text = title
            styleAction(primary)
            setOnClickListener { action() }
        }
        place(button,gap)
        return button
    }
    private fun LinearLayout.card(gap: Int = 16, body: LinearLayout.() -> Unit) {
        val box = column().apply {
            background = surface(panel)
            setPadding(dp(19),dp(16),dp(19),dp(16))
            body()
        }
        place(box,gap)
    }
    private fun tell(msg: String) = Toast.makeText(this,msg,Toast.LENGTH_LONG).show()
    private fun render() {
        page.removeAllViews()
        page.label("WinIsland",20,white,bold = true)
        updateBanner = page.button("Review update", primary = true) { checkUpdates() }
        if (pin.isEmpty()) setup() else home()
        with(page) {
            label("WINISLAND  ·  v" + installed.versionName, 12, mint, 28, bold = true)
            checkButton = button("Check for updates") { checkUpdates() }
            updateLabel()
            place(Switch(this@MainActivity).apply {
                setText(R.string.automatic_updates)
                setTextColor(white)
                textSize = 16f
                isChecked = automatic
                setOnCheckedChangeListener { _, value ->
                    settings.edit().putBoolean("autoUpdates", value).apply()
                    Updates.schedule(this@MainActivity)
                    if (value && Build.VERSION.SDK_INT >= 33 &&
                        checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED)
                        notificationPermission.launch(Manifest.permission.POST_NOTIFICATIONS)
                }
            }, 4, 50)
            label("Get a notification and an update prompt when you open the app. You choose when to install.", 14, subtle, 3)
        }
    }

    private fun setup() = with(page) {
        place(IslandMark(this@MainActivity,true),12,104)
        label("Pair your PC",30,gap = 18,bold = true,center = true)
        label("Right-click WinIsland in the Windows system tray and choose Pair phone.",16,subtle,9,center = true)
        button("Scan QR code",20,true) {
            scanner.launch(ScanOptions().setDesiredBarcodeFormats(ScanOptions.QR_CODE)
                .setPrompt("Scan the code on your PC").setBeepEnabled(false)
                .setBarcodeImageEnabled(false).setOrientationLocked(false))
        }
        card(18) {
            label("OR ENTER THE PC CODE",12,mint,bold = true).letterSpacing = .11f
            val code = EditText(this@MainActivity).apply {
                id = android.R.id.input
                inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_CAP_CHARACTERS or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
                filters = arrayOf(InputFilter.AllCaps(),InputFilter.LengthFilter(23))
                setSingleLine()
                imeOptions = EditorInfo.IME_ACTION_DONE
                typeface = Typeface.MONOSPACE
                textSize = 19f
                setTextColor(white)
                setHintTextColor(Color.rgb(135,143,154))
                hint = "AB12 CD34 EF56 7890"
                contentDescription = "PC code"
                setPadding(dp(12),0,dp(12),0)
                background = surface(bg,12)
                gravity = Gravity.CENTER
            }
            place(code,16,56)
            fun connect() {
                val value = code.text.toString().uppercase().replace(Regex("[\\s-]"),"")
                if (!value.matches(Regex("[0-9A-F]{16}"))) {
                    code.error = "Use all 16 characters from your PC"
                    code.requestFocus()
                    return
                }
                getSystemService(InputMethodManager::class.java).hideSoftInputFromWindow(code.windowToken,0)
                settings.edit().putString("pin",value).apply()
                startReceiver()
            }
            code.setOnEditorActionListener { _,action,_ ->
                if (action == EditorInfo.IME_ACTION_DONE) { connect(); true } else false
            }
            button("Start receiving",14) { connect() }
        }
        label("Only this PC can send files. Both devices need to be on the same Wi-Fi.",14,subtle,21,center = true)
    }

    private fun startReceiver() {
        setReceiving(true)
        if (Build.VERSION.SDK_INT >= 33 && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED)
            requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS),17)
    }

    private val batteryAllowed get() = getSystemService(PowerManager::class.java)
        .isIgnoringBatteryOptimizations(packageName)
    private val restricted get() = getSystemService(ActivityManager::class.java).isBackgroundRestricted

    // Incoming local Wi-Fi transfers cannot use cloud push to wake a sleeping phone.
    @android.annotation.SuppressLint("BatteryLife")
    private fun backgroundSettings() {
        val app = Uri.parse("package:" + packageName)
        val details = Intent(android.provider.Settings.ACTION_APPLICATION_DETAILS_SETTINGS,app)
        val request = Intent(android.provider.Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS,app)
        runCatching { startActivity(if (restricted || batteryAllowed) details else request) }
            .recoverCatching { startActivity(details) }
            .onFailure { tell("In Android settings, open Apps → WinIsland → Battery.") }
    }

    private fun home() = with(page) {
        val state = receiver.state
        val active = state.active
        val ready = state.ready
        val name = settings.getString("alias","WinIsland")
        place(IslandMark(this@MainActivity,ready),10,118)
        label(if (state.phase == Phase.READY) "Ready to receive" else state.title,27,white,7,true,true)
        label(when {
            ready -> "Choose $name on your PC"
            state.phase == Phase.FAILED -> "Tap Resume to try again"
            state.phase == Phase.BLOCKED -> "Android has limited background access"
            active -> "Connect both devices to the same Wi-Fi"
            else -> "Your PC stays paired while receiving is off"
        },15,subtle,6,center = true)
        button(if (active) "Pause receiving" else "Resume receiving",21,!active) {
            if (receiver.state.active) setReceiving(false) else startReceiver()
        }
        button("Send files to PC",12,active) { pick.launch(arrayOf("*/*")) }
        label("Or select files in another app and tap Share → WinIsland.",14,subtle,9,center = true)
        val last = settings.getString("last",null)
        if (last != null) card {
            label("LAST RECEIVED",12,mint,bold = true).letterSpacing = .1f
            label(last,17,white,7,true).apply { maxLines = 2; ellipsize = android.text.TextUtils.TruncateAt.MIDDLE }
            val size = Formatter.formatShortFileSize(this@MainActivity,settings.getLong("size",0))
            val whenText = DateUtils.getRelativeTimeSpanString(settings.getLong("time",0))
            label("$size   ·   $whenText",14,subtle,4)
            tapSurface(radius = 20)
            setOnClickListener { openFile() }
        }
        card {
            val pc = settings.getString("pc",null)?.takeIf { it.isNotBlank() } ?: "Waiting for first transfer"
            label("TRUSTED PC",12,mint,bold = true).letterSpacing = .1f
            label(pc,17,white,7,true)
            label(pin.take(16).chunked(4).joinToString(" "),14,subtle,3).typeface = Typeface.MONOSPACE
        }
        val folder = ReceiveFolder.current(this@MainActivity)
        card {
            label("SAVES TO",12,mint,bold = true).letterSpacing = .1f
            label(folder.label,17,white,7,true).apply {
                maxLines = 2
                ellipsize = android.text.TextUtils.TruncateAt.MIDDLE
            }
            if (settings.getBoolean("folderError",false)) {
                label("Can't save here. Check storage or choose a folder again.",14,Color.rgb(255,172,149),6)
            }
            val actions = LinearLayout(this@MainActivity)
            fun action(title: String, click: () -> Unit) {
                actions.addView(Button(this@MainActivity).apply {
                    text = title
                    styleAction(false)
                    textSize = 15f
                    setTextColor(mint)
                    setPadding(dp(4),0,dp(4),0)
                    tapSurface(fill = bg, radius = 13)
                    setOnClickListener { click() }
                },LinearLayout.LayoutParams(0,-2,1f).apply { if (actions.childCount > 0) marginStart = dp(10) })
            }
            action("Choose folder") {
                runCatching { chooseFolder.launch(folder.tree) }
                    .onFailure { tell("No folder picker is available on this phone.") }
            }
            action("Open folder") { openFolder(folder) }
            place(actions,14)
            if (folder.tree != null) label("Restore Downloads / WinIsland",14,subtle,6,center = true).apply {
                minHeight = dp(48)
                tapSurface()
                setOnClickListener { selectFolder(null) }
            }
        }
        val limited = restricted
        val allowed = batteryAllowed
        if (limited || !allowed || state.phase == Phase.BLOCKED) {
            card {
                label("Receive with the screen off",17,white,bold = true)
                label(if (limited || allowed)
                    "Open Battery in app settings and allow unrestricted background use if transfers stop when you leave WinIsland."
                else
                    "Android may pause Wi-Fi when your phone sleeps. Allowing background use can keep transfers working and may use more battery.",
                    14,subtle,6)
                button(if (limited || allowed) "Open app settings" else "Allow background use",12,true) {
                    backgroundSettings()
                }
            }
        }
        val boot = Switch(this@MainActivity).apply {
            setText(R.string.resume_on_boot)
            setTextColor(white)
            textSize = 16f
            isChecked = settings.getBoolean("boot",false)
            setOnCheckedChangeListener { _,v -> settings.edit().putBoolean("boot",v).apply() }
        }
        place(boot,12,50)
        if (Build.VERSION.SDK_INT >= 33) {
            button("Add Quick Settings tile",6) {
                getSystemService(android.app.StatusBarManager::class.java).requestAddTileService(
                    ComponentName(this@MainActivity,ReceiveTile::class.java),"WinIsland",
                    Icon.createWithResource(this@MainActivity,R.drawable.ic_receive),mainExecutor
                ) { result ->
                    if (result == android.app.StatusBarManager.TILE_ADD_REQUEST_RESULT_TILE_ALREADY_ADDED)
                        tell("WinIsland is already in Quick Settings")
                }
            }
        } else label("Edit Quick Settings to add the WinIsland tile.",14,subtle,8)
        label("Forget PC",15,subtle,7,center = true).apply {
            minHeight = dp(50)
            tapSurface(fill = Color.TRANSPARENT)
            setOnClickListener {
                AlertDialog.Builder(this@MainActivity).setTitle("Forget this PC?")
                    .setMessage("Receiving will stop. Files you already saved will stay on your phone.")
                    .setNegativeButton("Cancel",null).setPositiveButton("Forget") { _,_ ->
                        synchronized(settings) {
                            setReceiving(false)
                            settings.edit().remove("pin").remove("pc").remove("pcAddress").apply()
                        }
                    }.show()
            }
        }
    }

    private fun openFile() {
        val uri = Uri.parse(settings.getString("uri",""))
        val action = Intent(Intent.ACTION_VIEW).setDataAndType(uri,settings.getString("mime","application/octet-stream"))
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        runCatching { startActivity(action) }.onFailure { openFolder(ReceiveFolder.last(this)) }
    }
}
