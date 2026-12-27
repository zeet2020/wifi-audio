package com.wifiaudio.receiver;

import android.Manifest;
import android.app.Activity;
import android.app.AlertDialog;
import android.content.Intent;
import android.content.SharedPreferences;
import android.graphics.Insets;
import android.os.Build;
import android.os.Bundle;
import android.view.View;
import android.view.WindowInsets;
import android.widget.AdapterView;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.PopupMenu;
import android.widget.RadioGroup;
import android.widget.ScrollView;
import android.widget.SeekBar;
import android.widget.Spinner;
import android.widget.TextView;
import java.net.Inet4Address;
import java.net.InetAddress;
import java.net.NetworkInterface;
import java.net.SocketException;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;

public class MainActivity extends Activity {
    private static final int MAX_DB = 12;
    /** Position is the number Native.setChannel() wants. */
    private static final List<Integer> CHANNELS = Arrays.asList(R.id.stereo, R.id.left, R.id.right);

    /** Gain of each band in dB, in the order of R.array.presets. The entry after these is Custom. */
    private static final int[][] PRESETS = {
        {0, 0, 0, 0, 0}, {6, 4, 0, 0, 0}, {0, 0, 0, 4, 6}, {-6, -2, 3, 4, 0}, {5, 2, -2, 2, 4}, {-1, 2, 4, 2, -1},
    };
    /** Setting: the last curve that is not a preset. */
    private static final String CUSTOM = "custom";

    private final List<SeekBar> gains = new ArrayList<>();
    private Spinner preset;
    private int shown; // position of the preset list the last time we set or read it
    private SharedPreferences settings;
    private TextView broadcasting, name, status, hint;
    private Button start, mute;
    private View equalizer;
    private final Runnable refresh = this::refresh;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        settings = ReceiverService.settings(this);
        setContentView(R.layout.main);
        findViewById(R.id.root).setOnApplyWindowInsetsListener(MainActivity::keepClearOfSystemBars);
        broadcasting = findViewById(R.id.broadcasting);
        name = findViewById(R.id.name);
        status = findViewById(R.id.status);
        hint = findViewById(R.id.hint);
        start = findViewById(R.id.start);
        equalizer = findViewById(R.id.equalizer);
        mute = findViewById(R.id.mute);

        start.setOnClickListener(v -> {
            startReceiver();
            status.postDelayed(refresh, 50);
        });
        findViewById(R.id.menu).setOnClickListener(this::showMenu);
        mute.setOnClickListener(v -> {
            startService(new Intent(this, ReceiverService.class).setAction(ReceiverService.MUTE));
            status.postDelayed(refresh, 50);
        });
        setUpChannel();
        setUpEqualizer();
        Object open = getLastNonConfigurationInstance(); // null when launched, not just rotated
        showEqualizer(Boolean.TRUE.equals(open));
        findViewById(R.id.show_equalizer).setOnClickListener(v -> showEqualizer(equalizer.getVisibility() != View.VISIBLE));

        if (open == null) {
            startReceiver();
            if (Build.VERSION.SDK_INT >= 33) {
                requestPermissions(new String[] {Manifest.permission.POST_NOTIFICATIONS}, 0);
            }
        }
    }

    private void startReceiver() {
        startForegroundService(new Intent(this, ReceiverService.class));
    }

    private void showMenu(View button) {
        PopupMenu menu = new PopupMenu(this, button);
        menu.getMenu().add(R.string.settings).setOnMenuItemClickListener(item -> {
            startActivity(new Intent(this, SettingsActivity.class));
            return true;
        });
        menu.getMenu().add(R.string.about).setOnMenuItemClickListener(item -> {
            new AlertDialog.Builder(this).setTitle(R.string.app_name)
                    .setMessage(SettingsActivity.version(this) + "\n\n" + getString(R.string.about_text))
                    .setPositiveButton(android.R.string.ok, null).show();
            return true;
        });
        menu.getMenu().add(R.string.exit).setOnMenuItemClickListener(item -> {
            stopService(new Intent(this, ReceiverService.class)); // just closing the app would let it play on
            finishAndRemoveTask();
            return true;
        });
        menu.show();
    }

    private void showEqualizer(boolean show) {
        equalizer.setVisibility(show ? View.VISIBLE : View.GONE);
        ((Button) findViewById(R.id.show_equalizer)).setText(show ? R.string.hide_equalizer : R.string.show_equalizer);
    }

    /** Tells the next onCreate() that this is a rotation or similar, and whether the equalizer is open. */
    @Override
    public Object onRetainNonConfigurationInstance() {
        return equalizer.getVisibility() == View.VISIBLE;
    }

    @Override
    public void onRequestPermissionsResult(int request, String[] permissions, int[] results) {
        // The receiver started before the answer, so its notification has to be shown again.
        if (running()) startReceiver();
    }

    static WindowInsets keepClearOfSystemBars(View view, WindowInsets in) {
        if (Build.VERSION.SDK_INT >= 30) {
            Insets bars = in.getInsets(WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout());
            view.setPadding(bars.left, bars.top, bars.right, bars.bottom);
        } else {
            view.setPadding(in.getSystemWindowInsetLeft(), in.getSystemWindowInsetTop(),
                    in.getSystemWindowInsetRight(), in.getSystemWindowInsetBottom());
        }
        return in;
    }

    private void setUpChannel() {
        RadioGroup channel = findViewById(R.id.channel);
        channel.check(CHANNELS.get(settings.getInt(ReceiverService.CHANNEL, 0)));
        channel.setOnCheckedChangeListener((group, id) -> {
            int choice = CHANNELS.indexOf(id);
            settings.edit().putInt(ReceiverService.CHANNEL, choice).apply();
            Native.setChannel(choice);
        });
    }

    private void setUpEqualizer() {
        LinearLayout bands = findViewById(R.id.bands);
        for (int i = 0; Native.eqHz(i) > 0; i++) {
            int band = i, hz = Native.eqHz(i);
            View row = getLayoutInflater().inflate(R.layout.band, bands, false);
            String name = hz < 1000 ? getString(R.string.hz, hz)
                    : getString(R.string.khz, hz % 1000 == 0 ? "" + hz / 1000 : "" + hz / 1000f);
            ((TextView) row.findViewById(R.id.band_name)).setText(name);
            TextView value = row.findViewById(R.id.band_value);
            SeekBar gain = row.findViewById(R.id.band_gain);
            gain.setContentDescription(name);
            onChange(gain, -MAX_DB, MAX_DB, settings.getInt(ReceiverService.EQ + band, 0), (db, byHand) -> {
                show(value, gain, db == 0 ? getString(R.string.db, 0).replace("+", "") : getString(R.string.db, db));
                settings.edit().putInt(ReceiverService.EQ + band, db).apply();
                Native.setEq(band, db);
                if (byHand) showPreset();
            });
            gains.add(gain);
            bands.addView(row);
        }
        preset = findViewById(R.id.preset);
        showPreset();
        preset.setOnItemSelectedListener(new AdapterView.OnItemSelectedListener() {
            // Android also calls this after showPreset(). The sliders already have these values then.
            @Override public void onItemSelected(AdapterView<?> list, View item, int choice, long id) {
                if (choice == PRESETS.length && choice != shown) showEqualizer(true); // picked by hand, to adjust it
                shown = choice;
                for (int band = 0; band < gains.size(); band++) {
                    SeekBar gain = gains.get(band);
                    int now = gain.getProgress() - MAX_DB;
                    gain.setProgress(MAX_DB + (choice < PRESETS.length ? PRESETS[choice][band]
                            : settings.getInt(CUSTOM + band, now)), true);
                }
            }
            @Override public void onNothingSelected(AdapterView<?> list) {}
        });
    }

    /** Selects the preset the sliders are at. Any other curve is Custom, and kept for when that is picked again. */
    private void showPreset() {
        int[] curve = gains.stream().mapToInt(gain -> gain.getProgress() - MAX_DB).toArray();
        int match = 0;
        while (match < PRESETS.length && !Arrays.equals(PRESETS[match], curve)) match++;
        if (match == PRESETS.length) {
            SharedPreferences.Editor edit = settings.edit();
            for (int band = 0; band < curve.length; band++) edit.putInt(CUSTOM + band, curve[band]);
            edit.apply();
        }
        shown = match;
        preset.setSelection(match);
    }

    interface Change { void to(int value, boolean byHand); }

    /**
     * Sets the slider and calls `change` with that value now and with every later one.
     * The slider itself counts from 0: Android 8 ignores SeekBar.setMin() when it is dragged.
     */
    static void onChange(SeekBar bar, int min, int max, int start, Change change) {
        bar.setMax(max - min);
        bar.setProgress(start - min);
        change.to(min + bar.getProgress(), false);
        bar.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener() {
            @Override public void onProgressChanged(SeekBar b, int progress, boolean fromUser) { change.to(min + progress, fromUser); }
            @Override public void onStartTrackingTouch(SeekBar b) {}
            @Override public void onStopTrackingTouch(SeekBar b) {}
        });
    }

    /** The value next to a slider, also what a screen reader says instead of a percentage. */
    static void show(TextView view, SeekBar bar, String value) {
        view.setText(value);
        if (Build.VERSION.SDK_INT >= 30) bar.setStateDescription(value);
    }

    static boolean running() {
        return Native.stat(Native.PACKETS) >= 0;
    }

    private void refresh() {
        String announced = ReceiverService.announcedAs, addresses = pcCommands();
        set(broadcasting, getString(announced == null ? R.string.not_broadcasting : R.string.broadcasting));
        set(name, announced == null ? "" : getString(R.string.quoted, announced));
        name.setVisibility(announced == null ? View.GONE : View.VISIBLE);
        boolean running = running(), playing = Native.stat(Native.PLAYING) == 1;
        set(status, getString(!running ? R.string.stopped : ReceiverService.muted ? R.string.muted
                : playing ? R.string.playing : R.string.waiting));
        set(hint, playing ? getString(R.string.hint_playing)
                : addresses.isEmpty() ? getString(R.string.hint_no_wifi)
                : !running ? getString(R.string.hint_stopped)
                : announced == null ? getString(R.string.hint_starting)
                : getString(R.string.hint_waiting, announced));
        start.setVisibility(running ? View.GONE : View.VISIBLE);
        set(mute, getString(ReceiverService.muted ? R.string.unmute : R.string.mute));
        mute.setVisibility(running ? View.VISIBLE : View.GONE);
        status.removeCallbacks(refresh);
        status.postDelayed(refresh, 300);
    }

    /** Leaves unchanged text alone, or a screen reader would repeat it all the time. */
    static void set(TextView view, String text) {
        if (!text.contentEquals(view.getText())) view.setText(text);
    }

    static String pcCommands() {
        StringBuilder all = new StringBuilder();
        try {
            for (NetworkInterface nic : Collections.list(NetworkInterface.getNetworkInterfaces())) {
                // Skips mobile data (rmnet, ccmni) and VPNs, which the PC cannot reach.
                if (!nic.getName().matches("(wlan|swlan|ap|eth).*")) continue;
                for (InetAddress a : Collections.list(nic.getInetAddresses())) {
                    if (a instanceof Inet4Address) {
                        all.append("wifi-audio ").append(a.getHostAddress()).append(':').append(Native.PORT).append('\n');
                    }
                }
            }
        } catch (SocketException e) {
            return "";
        }
        return all.toString().trim();
    }

    @Override
    protected void onStart() {
        super.onStart();
        if (!running()) ((ScrollView) findViewById(R.id.scroll)).scrollTo(0, 0); // to the Start button
        refresh();
    }

    @Override
    protected void onStop() {
        super.onStop();
        status.removeCallbacks(refresh);
    }
}
