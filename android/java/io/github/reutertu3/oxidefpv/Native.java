package io.github.reutertu3.oxidefpv;

import java.lang.ref.WeakReference;

/** The boundary to the Rust library (liboxidefpv.so). Rust calls the static methods at the end from its threads. */
final class Native {
    static {
        System.loadLibrary("oxidefpv");
    }

    private Native() {}

    static native void init(String filesDir, String moviesDir);

    /** The surface below the interface that MediaCodec renders into, or null when it is gone. */
    static native void videoSurface(Object surface);

    /** The transparent surface for the interface, or null when it is gone. */
    static native void overlaySurface(Object surface);

    /** action: 0 down, 1 up, 2 move, 3 cancel. Position in pixels. */
    static native void touch(int action, float x, float y);

    static native void metrics(float density, int left, int top, int right, int bottom, float refresh);

    /** Returns true when the interface used the back key (it closed a panel). */
    static native boolean back();

    static native void usbPermission(String name);

    static native void usbOpened(int fd, int vendor, int product, String name);

    static native void usbClosed();

    static native void setRecordFolder(String uri, String name);

    /** PowerManager.THERMAL_STATUS_*. */
    static native void thermal(int status);

    /** Returns null when the key is stored, else the reason why not. */
    static native String setKey(byte[] key);

    // Calls from Rust.

    static WeakReference<MainActivity> activity = new WeakReference<>(null);

    static void onVideoSize(int width, int height) {
        MainActivity a = activity.get();
        if (a != null) a.runOnUiThread(() -> a.setVideoSize(width, height));
    }

    /** The area for the video in pixels (left, top, right, bottom): bars beside the video take the rest. */
    static volatile int[] videoArea;
    /** 0 fit, 1 fill (cut at two edges), 2 stretch. */
    static volatile int videoScale;

    static void setVideoArea(int left, int top, int right, int bottom, int scale) {
        videoArea = new int[] {left, top, right, bottom};
        videoScale = scale;
        MainActivity a = activity.get();
        if (a != null) a.runOnUiThread(a::fitVideo);
    }

    /** folder: a document tree URI that the user selected, or empty for Movies/OxideFPV. */
    static void onRecordingSaved(String path, String folder) {
        MainActivity a = activity.get();
        if (a != null) a.publishRecording(path, folder);
    }

    static void pickRecordFolder() {
        MainActivity a = activity.get();
        if (a != null) a.runOnUiThread(a::pickRecordFolder);
    }

    static void pickKey() {
        MainActivity a = activity.get();
        if (a != null) a.runOnUiThread(a::pickKey);
    }

    static void alarm(boolean sound, boolean vibrate) {
        MainActivity a = activity.get();
        if (a != null) a.runOnUiThread(() -> a.alarm(sound, vibrate));
    }

    static void requestUsb() {
        MainActivity a = activity.get();
        if (a != null) a.runOnUiThread(() -> a.scanUsb(true));
    }
}
