package io.github.reutertu3.oxidefpv;

import android.app.Activity;
import android.app.PendingIntent;
import android.content.BroadcastReceiver;
import android.content.ContentResolver;
import android.content.ContentValues;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.graphics.Color;
import android.graphics.PixelFormat;
import android.media.AudioManager;
import android.net.wifi.WifiManager;
import android.media.ToneGenerator;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbDeviceConnection;
import android.hardware.usb.UsbManager;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Environment;
import android.os.PowerManager;
import android.os.VibrationEffect;
import android.os.Vibrator;
import android.provider.DocumentsContract;
import android.provider.MediaStore;
import android.view.Display;
import android.view.DisplayCutout;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.SurfaceHolder;
import android.view.SurfaceView;
import android.view.View;
import android.view.Window;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.WindowManager;
import android.widget.FrameLayout;
import android.widget.Toast;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.InputStream;
import java.io.OutputStream;

/**
 * The only activity. It holds two surfaces: the video (MediaCodec renders into it) and above it the transparent
 * interface (Rust draws it with EGL). Java does only what needs the framework: USB permission, the key file picker
 * and the copy of a recording to Movies/OxideFPV.
 */
public final class MainActivity extends Activity {
    private static final String USB_PERMISSION = "io.github.reutertu3.oxidefpv.USB_PERMISSION";
    private static final int PICK_KEY = 1;
    private static final int PICK_FOLDER = 2;
    private static final int REALTEK = 0x0bda;

    /** The USB IDs of the RTL8812AU adapters that the driver operates (rtl8812au::IDS). */
    private static final int[][] ADAPTERS = {
        {0x0bda, 0x8812}, {0x0bda, 0x881a}, {0x0bda, 0x881b}, {0x0bda, 0x881c}, {0x0409, 0x0408}, {0x0411, 0x025d},
        {0x04bb, 0x0952}, {0x050d, 0x1106}, {0x050d, 0x1109}, {0x0586, 0x3426}, {0x0789, 0x016e}, {0x07b8, 0x8812},
        {0x0846, 0x9051}, {0x0b05, 0x17d2}, {0x0df6, 0x0074}, {0x0e66, 0x0022}, {0x1058, 0x0632}, {0x13b1, 0x003f},
        {0x148f, 0x9097}, {0x1740, 0x0100}, {0x2001, 0x330e}, {0x2001, 0x3313}, {0x2001, 0x3315}, {0x2001, 0x3316},
        {0x2019, 0xab30}, {0x20f4, 0x805b}, {0x2357, 0x0101}, {0x2357, 0x0103}, {0x2357, 0x010d}, {0x2357, 0x010e},
        {0x2357, 0x010f}, {0x2357, 0x0122}, {0x2604, 0x0012}, {0x7392, 0xa822},
    };

    private SurfaceView video;
    private UsbManager usb;
    private UsbDevice openDevice;
    private UsbDeviceConnection connection;
    private int videoWidth = 16, videoHeight = 9;
    private ToneGenerator tone;
    private WifiManager.WifiLock wifiLock;
    private PowerManager.OnThermalStatusChangedListener thermal;

    private final BroadcastReceiver usbReceiver = new BroadcastReceiver() {
        @Override
        public void onReceive(Context context, Intent intent) {
            UsbDevice device = intent.getParcelableExtra(UsbManager.EXTRA_DEVICE);
            String action = intent.getAction();
            if (UsbManager.ACTION_USB_DEVICE_DETACHED.equals(action)) {
                if (device != null && openDevice != null && device.getDeviceName().equals(openDevice.getDeviceName())) {
                    closeUsb();
                }
            } else if (UsbManager.ACTION_USB_DEVICE_ATTACHED.equals(action)) {
                scanUsb(true);
            } else if (USB_PERMISSION.equals(action)) {
                if (intent.getBooleanExtra(UsbManager.EXTRA_PERMISSION_GRANTED, false) && device != null) {
                    openUsb(device);
                } else {
                    toast("OxideFPV has no access to the adapter.");
                }
            }
        }
    };

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        Window window = getWindow();
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        // The app lays out under the system bars and the cutout itself.
        if (Build.VERSION.SDK_INT >= 30) window.setDecorFitsSystemWindows(false);
        if (Build.VERSION.SDK_INT >= 28) {
            WindowManager.LayoutParams lp = window.getAttributes();
            // The video goes below the cutout; the interface keeps out of it (insets in sendMetrics).
            lp.layoutInDisplayCutoutMode = Build.VERSION.SDK_INT >= 30
                    ? WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
                    : WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
            window.setAttributes(lp);
        }

        // The highest refresh rate at the current resolution: some phones give an app 60 Hz unless it asks. Scrolling
        // is then smooth on 90 and 120 Hz displays.
        Display.Mode current = display().getMode();
        Display.Mode best = current;
        for (Display.Mode m : display().getSupportedModes()) {
            if (m.getPhysicalWidth() == current.getPhysicalWidth()
                    && m.getPhysicalHeight() == current.getPhysicalHeight()
                    && m.getRefreshRate() > best.getRefreshRate()) {
                best = m;
            }
        }
        WindowManager.LayoutParams modeLp = window.getAttributes();
        modeLp.preferredDisplayModeId = best.getModeId();
        window.setAttributes(modeLp);

        // Constant clock speeds over a long flight, in place of a fast start and throttling later.
        PowerManager power = (PowerManager) getSystemService(Context.POWER_SERVICE);
        if (power != null && power.isSustainedPerformanceModeSupported()) {
            window.setSustainedPerformanceMode(true);
        }

        File movies = getExternalFilesDir(Environment.DIRECTORY_MOVIES);
        if (movies == null) movies = new File(getFilesDir(), "Movies");
        Native.init(getFilesDir().getAbsolutePath(), movies.getAbsolutePath());
        Native.activity = new java.lang.ref.WeakReference<>(this);

        FrameLayout root = new FrameLayout(this);
        root.setBackgroundColor(Color.BLACK);

        video = new SurfaceView(this);
        video.getHolder().addCallback(new SurfaceHolder.Callback() {
            @Override public void surfaceCreated(SurfaceHolder h) { Native.videoSurface(h.getSurface()); }
            @Override public void surfaceChanged(SurfaceHolder h, int f, int w, int ht) {}
            @Override public void surfaceDestroyed(SurfaceHolder h) { Native.videoSurface(null); }
        });
        root.addView(video, new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT, Gravity.CENTER));

        SurfaceView overlay = new SurfaceView(this);
        overlay.setZOrderMediaOverlay(true);
        overlay.getHolder().setFormat(PixelFormat.TRANSLUCENT);
        overlay.getHolder().addCallback(new SurfaceHolder.Callback() {
            @Override public void surfaceCreated(SurfaceHolder h) { Native.overlaySurface(h.getSurface()); }
            @Override public void surfaceChanged(SurfaceHolder h, int f, int w, int ht) { sendMetrics(); }
            @Override public void surfaceDestroyed(SurfaceHolder h) { Native.overlaySurface(null); }
        });
        overlay.setOnTouchListener((v, e) -> {
            int action;
            switch (e.getActionMasked()) {
                case MotionEvent.ACTION_DOWN: action = 0; break;
                case MotionEvent.ACTION_UP: action = 1; break;
                case MotionEvent.ACTION_MOVE: action = 2; break;
                case MotionEvent.ACTION_CANCEL: action = 3; break;
                default: return true;
            }
            Native.touch(action, e.getX(0), e.getY(0));
            return true;
        });
        root.addView(overlay, new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT));
        root.setOnApplyWindowInsetsListener((v, insets) -> {
            sendMetrics(insets);
            return insets;
        });
        root.addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) -> fitVideo());
        setContentView(root);

        usb = (UsbManager) getSystemService(Context.USB_SERVICE);
        IntentFilter filter = new IntentFilter();
        filter.addAction(UsbManager.ACTION_USB_DEVICE_DETACHED);
        filter.addAction(UsbManager.ACTION_USB_DEVICE_ATTACHED);
        filter.addAction(USB_PERMISSION);
        if (Build.VERSION.SDK_INT >= 33) {
            registerReceiver(usbReceiver, filter, Context.RECEIVER_NOT_EXPORTED);
        } else {
            registerReceiver(usbReceiver, filter);
        }
        scanUsb(true);
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        if (UsbManager.ACTION_USB_DEVICE_ATTACHED.equals(intent.getAction())) scanUsb(true);
    }

    @Override
    protected void onResume() {
        super.onResume();
        hideSystemBars();
        // Video over the Wi-Fi of the phone (UDP): no power save and no scans while the app is in front.
        if (wifiLock == null) {
            WifiManager wifi = (WifiManager) getApplicationContext().getSystemService(Context.WIFI_SERVICE);
            if (wifi != null) {
                int mode = Build.VERSION.SDK_INT >= 29
                        ? WifiManager.WIFI_MODE_FULL_LOW_LATENCY
                        : WifiManager.WIFI_MODE_FULL_HIGH_PERF;
                wifiLock = wifi.createWifiLock(mode, "oxidefpv:udp");
                wifiLock.setReferenceCounted(false);
            }
        }
        if (wifiLock != null) wifiLock.acquire();
        if (Build.VERSION.SDK_INT >= 29 && thermal == null) {
            PowerManager pm = (PowerManager) getSystemService(Context.POWER_SERVICE);
            thermal = Native::thermal;
            pm.addThermalStatusListener(thermal);
            Native.thermal(pm.getCurrentThermalStatus());
        }
        // An adapter that is open needs the service (Android may refuse to start it from the background).
        if (connection != null) LinkService.start(this);
        Native.activity = new java.lang.ref.WeakReference<>(this);
    }

    @Override
    public void onWindowFocusChanged(boolean focus) {
        super.onWindowFocusChanged(focus);
        if (focus) hideSystemBars();
    }

    @Override
    protected void onPause() {
        if (wifiLock != null) wifiLock.release();
        super.onPause();
    }

    @Override
    protected void onDestroy() {
        if (Build.VERSION.SDK_INT >= 29 && thermal != null) {
            ((PowerManager) getSystemService(Context.POWER_SERVICE)).removeThermalStatusListener(thermal);
            thermal = null;
        }
        unregisterReceiver(usbReceiver);
        if (isFinishing()) closeUsb();
        super.onDestroy();
    }

    @Override
    @SuppressWarnings("deprecation")
    public void onBackPressed() {
        if (!Native.back()) super.onBackPressed();
    }

    @SuppressWarnings("deprecation")
    private Display display() {
        return Build.VERSION.SDK_INT >= 30 ? getDisplay() : getWindowManager().getDefaultDisplay();
    }

    private void hideSystemBars() {
        View decor = getWindow().getDecorView();
        if (Build.VERSION.SDK_INT >= 30) {
            WindowInsetsController c = decor.getWindowInsetsController();
            if (c != null) {
                c.hide(WindowInsets.Type.systemBars());
                c.setSystemBarsBehavior(WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
            }
        } else {
            decor.setSystemUiVisibility(View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY | View.SYSTEM_UI_FLAG_FULLSCREEN
                    | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION | View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                    | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN);
        }
    }

    private void sendMetrics() {
        WindowInsets insets = getWindow().getDecorView().getRootWindowInsets();
        if (insets != null) sendMetrics(insets);
    }

    /** The interface keeps out of the display cutout; the video goes below it. */
    private void sendMetrics(WindowInsets insets) {
        int l = 0, t = 0, r = 0, b = 0;
        if (Build.VERSION.SDK_INT >= 30) {
            android.graphics.Insets i = insets.getInsets(WindowInsets.Type.displayCutout());
            l = i.left; t = i.top; r = i.right; b = i.bottom;
        } else if (Build.VERSION.SDK_INT >= 28) {
            DisplayCutout c = insets.getDisplayCutout();
            if (c != null) {
                l = c.getSafeInsetLeft(); t = c.getSafeInsetTop(); r = c.getSafeInsetRight(); b = c.getSafeInsetBottom();
            }
        }
        Native.metrics(getResources().getDisplayMetrics().density, l, t, r, b, display().getRefreshRate());
    }

    // Video size: the video surface keeps the aspect ratio of the picture, centred.

    void setVideoSize(int width, int height) {
        if (width <= 0 || height <= 0) return;
        videoWidth = width;
        videoHeight = height;
        fitVideo();
    }

    /** Fits, fills or stretches the video to the area that the interface gives (Native.videoArea), else to the whole
     * screen. */
    void fitVideo() {
        View parent = (View) video.getParent();
        int pw = parent.getWidth(), ph = parent.getHeight();
        if (pw == 0 || ph == 0) return;
        int[] a = Native.videoArea;
        int left = 0, top = 0, aw = pw, ah = ph;
        if (a != null && a[2] > a[0] && a[3] > a[1]) {
            left = Math.max(0, a[0]);
            top = Math.max(0, a[1]);
            aw = Math.min(pw, a[2]) - left;
            ah = Math.min(ph, a[3]) - top;
        }
        int w = aw, h = (int) ((long) aw * videoHeight / videoWidth);
        int scale = Native.videoScale;
        if (scale == 2) {
            h = ah;
        } else if ((scale == 1) != (h > ah)) {
            // Fit: the picture inside the area. Fill: the area inside the picture (Android cuts the surface).
            h = ah;
            w = (int) ((long) ah * videoWidth / videoHeight);
        }
        int x = left + (aw - w) / 2, y = top + (ah - h) / 2;
        FrameLayout.LayoutParams lp = (FrameLayout.LayoutParams) video.getLayoutParams();
        if (lp.width != w || lp.height != h || lp.leftMargin != x || lp.topMargin != y) {
            lp.width = w;
            lp.height = h;
            lp.gravity = Gravity.TOP | Gravity.START;
            lp.leftMargin = x;
            lp.topMargin = y;
            video.setLayoutParams(lp);
        }
    }

    // USB.

    private static boolean supported(UsbDevice d) {
        for (int[] id : ADAPTERS) {
            if (d.getVendorId() == id[0] && d.getProductId() == id[1]) return true;
        }
        return false;
    }

    /** Finds an adapter and opens it, or asks for the permission. `ask`: show the permission dialog. */
    void scanUsb(boolean ask) {
        if (connection != null) return;
        UsbDevice other = null;
        for (UsbDevice d : usb.getDeviceList().values()) {
            if (supported(d)) {
                if (usb.hasPermission(d)) {
                    openUsb(d);
                } else if (ask) {
                    Native.usbPermission(name(d));
                    Intent i = new Intent(USB_PERMISSION).setPackage(getPackageName());
                    int flags = Build.VERSION.SDK_INT >= 31 ? PendingIntent.FLAG_MUTABLE : 0;
                    usb.requestPermission(d, PendingIntent.getBroadcast(this, 0, i, flags));
                }
                return;
            }
            if (d.getVendorId() == REALTEK) other = d;
        }
        if (other != null) {
            // An adapter of another Realtek chip (RTL8812EU, RTL8731BU): the driver says that it does not operate it.
            Native.usbOpened(-1, other.getVendorId(), other.getProductId(), name(other));
        }
    }

    private static String name(UsbDevice d) {
        String n = d.getProductName();
        return n != null && !n.isEmpty() ? n : "USB adapter";
    }

    private void openUsb(UsbDevice d) {
        if (connection != null) return;
        UsbDeviceConnection c = usb.openDevice(d);
        if (c == null) {
            toast("The adapter cannot be opened.");
            return;
        }
        connection = c;
        openDevice = d;
        Native.usbOpened(c.getFileDescriptor(), d.getVendorId(), d.getProductId(), name(d));
        LinkService.start(this);
    }

    private void closeUsb() {
        if (connection == null) return;
        // Rust stops its receiver (and its copy of the descriptor) before the connection closes.
        Native.usbClosed();
        connection.close();
        connection = null;
        openDevice = null;
        LinkService.stop(this);
    }

    // Key file.

    void pickKey() {
        Intent i = new Intent(Intent.ACTION_OPEN_DOCUMENT);
        i.addCategory(Intent.CATEGORY_OPENABLE);
        i.setType("*/*");
        try {
            startActivityForResult(i, PICK_KEY);
        } catch (Exception e) {
            toast("No file picker on this device.");
        }
    }

    // Recording folder: a document tree that the app keeps access to.

    void pickRecordFolder() {
        Intent i = new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE);
        i.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_WRITE_URI_PERMISSION
                | Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION);
        try {
            startActivityForResult(i, PICK_FOLDER);
        } catch (Exception e) {
            toast("No folder picker on this device.");
        }
    }

    private void folderPicked(Uri tree) {
        try {
            getContentResolver().takePersistableUriPermission(tree,
                    Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_WRITE_URI_PERMISSION);
        } catch (SecurityException e) {
            toast("No permanent access to that folder.");
            return;
        }
        // "primary:DCIM/FPV" -> "DCIM/FPV"; the root of a volume has no path.
        String id = DocumentsContract.getTreeDocumentId(tree);
        int colon = id.indexOf(':');
        String name = colon >= 0 ? id.substring(colon + 1) : id;
        if (name.isEmpty()) name = colon >= 0 ? id.substring(0, colon) + " (root)" : "Selected folder";
        Native.setRecordFolder(tree.toString(), name);
        toast("Recordings go to " + name + ".");
    }

    @Override
    @SuppressWarnings("deprecation")
    protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        if (request == PICK_FOLDER && result == RESULT_OK && data != null && data.getData() != null) {
            folderPicked(data.getData());
            return;
        }
        if (request != PICK_KEY || result != RESULT_OK || data == null || data.getData() == null) return;
        try (InputStream in = getContentResolver().openInputStream(data.getData())) {
            if (in == null) return;
            ByteArrayOutputStream out = new ByteArrayOutputStream();
            byte[] buf = new byte[256];
            int n;
            while ((n = in.read(buf)) > 0 && out.size() <= 4096) out.write(buf, 0, n);
            String error = Native.setKey(out.toByteArray());
            toast(error == null ? "The gs.key is loaded." : error);
        } catch (Exception e) {
            toast("The file cannot be read: " + e.getMessage());
        }
    }

    // Recordings: from the app directory to the shared Movies/OxideFPV collection.

    /** Copies a recording into the selected folder. Returns false when the folder is gone or not writable. */
    private boolean copyToFolder(File file, String folder) {
        ContentResolver resolver = getContentResolver();
        Uri doc = null;
        try {
            Uri tree = Uri.parse(folder);
            Uri parent = DocumentsContract.buildDocumentUriUsingTree(tree, DocumentsContract.getTreeDocumentId(tree));
            doc = DocumentsContract.createDocument(resolver, parent, "video/mp4", file.getName());
            if (doc == null) return false;
            try (InputStream in = new FileInputStream(file); OutputStream out = resolver.openOutputStream(doc)) {
                byte[] buf = new byte[1 << 16];
                int n;
                while ((n = in.read(buf)) > 0) out.write(buf, 0, n);
            }
            file.delete();
            return true;
        } catch (Exception e) {
            if (doc != null) {
                try {
                    DocumentsContract.deleteDocument(resolver, doc);
                } catch (Exception ignored) {
                    // The partial file stays; the recording is still in the app folder.
                }
            }
            return false;
        }
    }

    void publishRecording(String path, String folder) {
        new Thread(() -> {
            File file = new File(path);
            String text;
            if (!folder.isEmpty() && copyToFolder(file, folder)) {
                text = "Recording saved to the selected folder.";
            } else if (Build.VERSION.SDK_INT >= 29) {
                ContentResolver resolver = getContentResolver();
                ContentValues values = new ContentValues();
                values.put(MediaStore.Video.Media.DISPLAY_NAME, file.getName());
                values.put(MediaStore.Video.Media.MIME_TYPE, "video/mp4");
                values.put(MediaStore.Video.Media.RELATIVE_PATH, Environment.DIRECTORY_MOVIES + "/OxideFPV");
                values.put(MediaStore.Video.Media.IS_PENDING, 1);
                Uri uri = resolver.insert(MediaStore.Video.Media.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY), values);
                try (InputStream in = new FileInputStream(file); OutputStream out = resolver.openOutputStream(uri)) {
                    byte[] buf = new byte[1 << 16];
                    int n;
                    while ((n = in.read(buf)) > 0) out.write(buf, 0, n);
                    values.clear();
                    values.put(MediaStore.Video.Media.IS_PENDING, 0);
                    resolver.update(uri, values, null, null);
                    file.delete();
                    text = "Recording saved to Movies/OxideFPV.";
                } catch (Exception e) {
                    if (uri != null) resolver.delete(uri, null, null);
                    text = "Recording kept in " + path;
                }
            } else {
                text = "Recording saved to " + path;
            }
            String t = text;
            runOnUiThread(() -> toast(t));
        }, "publish-recording").start();
    }

    // Link alarms: three short beeps on the alarm stream (audible with media muted) and a vibration pattern.

    void alarm(boolean sound, boolean vibrate) {
        if (sound) {
            try {
                if (tone == null) tone = new ToneGenerator(AudioManager.STREAM_ALARM, 90);
                tone.startTone(ToneGenerator.TONE_CDMA_ALERT_CALL_GUARD, 600);
            } catch (RuntimeException e) {
                tone = null;
            }
        }
        if (vibrate) {
            Vibrator v = (Vibrator) getSystemService(Context.VIBRATOR_SERVICE);
            if (v != null && v.hasVibrator()) {
                v.vibrate(VibrationEffect.createWaveform(new long[] {0, 150, 100, 150, 100, 150}, -1));
            }
        }
    }

    private void toast(String text) {
        Toast.makeText(this, text, Toast.LENGTH_LONG).show();
    }
}
