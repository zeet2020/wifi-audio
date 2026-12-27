package com.wifiaudio.receiver;

import static com.wifiaudio.receiver.MainActivity.running;
import static com.wifiaudio.receiver.MainActivity.set;

import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.os.Bundle;
import android.view.View;
import android.widget.SeekBar;
import android.widget.TextView;

/** What is rarely needed, and the version. */
public class SettingsActivity extends Activity {
    private static final int MIN_MS = 20, MAX_MS = 300;

    private TextView details;
    private View stop;
    private final Runnable refresh = this::refresh;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        setContentView(R.layout.settings);
        findViewById(R.id.root).setOnApplyWindowInsetsListener(MainActivity::keepClearOfSystemBars);
        findViewById(R.id.back).setOnClickListener(v -> finish());
        details = findViewById(R.id.details);
        stop = findViewById(R.id.stop);
        stop.setOnClickListener(v -> {
            stopService(new Intent(this, ReceiverService.class));
            finish(); // to the Start button
        });
        setUpBuffer();
        ((TextView) findViewById(R.id.version)).setText(version(this));
    }

    static String version(Context context) {
        try {
            return context.getString(R.string.version,
                    context.getPackageManager().getPackageInfo(context.getPackageName(), 0).versionName);
        } catch (PackageManager.NameNotFoundException e) {
            throw new AssertionError(e); // this is our own package
        }
    }

    private void setUpBuffer() {
        SharedPreferences settings = ReceiverService.settings(this);
        TextView value = findViewById(R.id.buffer_value);
        SeekBar buffer = findViewById(R.id.buffer);
        MainActivity.onChange(buffer, MIN_MS, MAX_MS, settings.getInt(ReceiverService.BUFFER_MS, 60), (ms, byHand) -> {
            MainActivity.show(value, buffer, getString(R.string.ms, ms));
            settings.edit().putInt(ReceiverService.BUFFER_MS, ms).apply();
            Native.setBufferMs(ms);
        });
    }

    private void refresh() {
        String addresses = MainActivity.pcCommands();
        set(details, addresses.isEmpty() ? getString(R.string.hint_no_wifi) : getString(R.string.manual, addresses)
                + (running() ? "\n\n" + getString(R.string.counters, Native.stat(Native.PACKETS), Native.stat(Native.LOST),
                        Native.stat(Native.LATE), Native.stat(Native.UNDERRUNS), Native.stat(Native.BUFFERED_MS)) : ""));
        stop.setVisibility(running() ? View.VISIBLE : View.GONE);
        details.removeCallbacks(refresh);
        details.postDelayed(refresh, 300);
    }

    @Override
    protected void onStart() {
        super.onStart();
        refresh();
    }

    @Override
    protected void onStop() {
        super.onStop();
        details.removeCallbacks(refresh);
    }
}
