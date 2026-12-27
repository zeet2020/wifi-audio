package com.wifiaudio.receiver;

/** Implemented in rust/src/android.rs. */
final class Native {
    static final int PORT = 46000;
    static final int PACKETS = 0, LOST = 1, LATE = 2, UNDERRUNS = 3, BUFFERED_MS = 4, PLAYING = 5;

    static { System.loadLibrary("receiver"); }

    /** 0 ok, 1 port in use, 2 no audio output. */
    static native int start(int port, int bufferMs);
    static native void stop();
    static native void setBufferMs(int ms);
    /** 0 stereo, 1 left, 2 right. These four also work while stopped. */
    static native void setChannel(int channel);
    static native void setMuted(boolean muted);
    /** Gain of an equalizer band, -12 to 12 dB. */
    static native void setEq(int band, int db);
    /** Centre of an equalizer band, 0 past the last one. */
    static native int eqHz(int band);
    /** -1 when stopped. */
    static native int stat(int which);

    private Native() {}
}
