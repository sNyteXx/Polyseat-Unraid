package polyseat.helper;

import android.Manifest;
import android.app.Activity;
import android.content.ActivityNotFoundException;
import android.content.Intent;
import android.content.pm.PackageInstaller;
import android.content.pm.PackageManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.text.InputType;
import android.view.Gravity;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputMethodManager;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import java.io.IOException;
import java.text.SimpleDateFormat;
import java.util.Date;
import java.util.List;
import java.util.Locale;
import java.util.Map;

/** The one page: whether it is connected, what is missing, and the question for a link. */
public final class MainActivity extends Activity {
    private final Look look = new Look(this);
    private ScrollView page;
    private LinearLayout column;
    private EditText address;
    private EditText code;

    /** What a link has asked for. Nothing happens before somebody has said yes to it. */
    private Invitation invitation;
    /** Why the last try to connect came to nothing. */
    private String trouble;
    private boolean joining;
    private boolean leaving;
    /** How much of the log it shows. */
    private int lines = 6;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        address = look.field("Adresse, etwa board.example:8443",
                InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);
        code = look.field("Code", InputType.TYPE_CLASS_TEXT
                | InputType.TYPE_TEXT_FLAG_CAP_CHARACTERS | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        code.setImeOptions(EditorInfo.IME_ACTION_GO);
        code.setOnEditorActionListener((view, action, event) -> {
            // A keyboard with keys tells twice, once for down and once for up.
            if (event == null || event.getAction() == KeyEvent.ACTION_DOWN) type();
            return true;
        });
        column = look.column();
        FrameLayout middle = new FrameLayout(this);
        middle.addView(column, new FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT, Gravity.CENTER_HORIZONTAL));
        look.clear(middle, 20);
        page = new ScrollView(this);
        page.addView(middle);
        setContentView(page);
        // Otherwise a rotated page, or one from the list of recent apps, would ask once more.
        if (state == null) read(getIntent());
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        read(intent);
        draw();
    }

    @Override
    protected void onResume() {
        super.onResume();
        HelperService.watch(this::draw);
        HelperService.start(this);
        HelperService.look();
        draw();
    }

    @Override
    protected void onPause() {
        HelperService.watch(null);
        // It may lead to a page of the settings, and what is changed there is news for the board.
        HelperService.look();
        super.onPause();
    }

    @Override
    public void onRequestPermissionsResult(int request, String[] names, int[] results) {
        // After a second no, Android does not even ask any more.
        boolean no = results.length > 0 && results[0] != PackageManager.PERMISSION_GRANTED;
        if (no && !shouldShowRequestPermissionRationale(names[0])) go(Device.notifications(this));
        HelperService.look();
        draw();
    }

    private void read(Intent intent) {
        boolean again = (intent.getFlags() & Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY) != 0;
        if (again || !Intent.ACTION_VIEW.equals(intent.getAction()) || joining) return;
        trouble = null;
        leaving = false;
        try {
            invitation = Invitation.link(String.valueOf(intent.getDataString()));
        } catch (Problem e) {
            invitation = null;
            trouble = e.getMessage();
        }
    }

    // ------------------------------------------------------- The page

    private void draw() {
        column.removeAllViews();
        look.add(column, look.small("Polyseat-Helfer, Version " + Device.version(this)), 4);
        if (trouble != null) look.add(column, look.trouble(trouble + "."), 16);
        if (invitation != null) {
            question();
            return;
        }
        Store store = Device.store(this);
        if (store.key() == null) {
            stranger(store);
        } else {
            friend(store);
        }
        missing();
        moonlights();
        if (Device.isSamsung()) samsung();
        recently();
        if (store.key() != null) farewell();
    }

    private void question() {
        String board = Device.store(this).key() == null ? null : Device.store(this).board();
        look.add(column, look.title("Mit diesem Board verbinden?"), 16);
        LinearLayout card = look.card(
                look.head(Invitation.shown(invitation.board)),
                look.body("Es kann dann auf diesem Gerät Moonlight öffnen und wieder verlassen, auch wenn"
                        + " niemand davor sitzt. Sag nur ja, wenn das dein Board ist."));
        if (board != null) {
            look.add(card, look.body(board.equals(invitation.board)
                    ? "Das Gerät ist schon damit verbunden und bekommt einen neuen Schlüssel."
                    : "Die Verbindung mit " + Invitation.shown(board) + " endet damit."), 8);
        }
        look.add(column, card, 20);
        look.add(column, joining ? look.body("Verbindet …") : look.pills(
                look.pill("Verbinden", () -> join(invitation)),
                look.quiet("Abbrechen", () -> {
                    invitation = null;
                    trouble = null;
                    draw();
                })), 20);
    }

    private void stranger(Store store) {
        // The board has thrown it out: the address is still there, but no key.
        String board = store.board();
        look.add(column, look.title(board == null ? "Noch nicht verbunden" : "Nicht mehr verbunden"), 16);
        look.add(column, look.body(board == null
                ? "Öffne auf diesem Gerät den Link, den das Board dafür zeigt. Du kannst Adresse und Code"
                        + " auch eintippen."
                : Invitation.shown(board) + " kennt dieses Gerät nicht mehr. Dort gibt es einen neuen"
                        + " Link und einen neuen Code."), 8);
        if (board != null && address.length() == 0) address.setText(Invitation.shown(board));
        LinearLayout card = look.card(address, code);
        look.add(card, joining ? look.body("Verbindet …") : look.pill("Verbinden", this::type), 14);
        look.add(column, card, 20);
    }

    private void friend(Store store) {
        String board = Invitation.shown(store.board());
        long since = HelperService.connected();
        String trouble = HelperService.trouble();
        look.add(column, look.title(since != 0 ? "Verbunden" : "Nicht verbunden"), 16);
        String name = store.name() == null || store.name().isEmpty() ? ""
                : " Dort heißt dieses Gerät „" + store.name() + "“.";
        String ready = Device.look(this).missing().isEmpty() ? " Es ist alles da, was es braucht." : "";
        look.add(column, look.body(since != 0 ? "Mit " + board + ", seit " + time(since) + "." + name + ready
                : trouble != null ? trouble + ". Der Helfer versucht es weiter mit " + board + "."
                : "Verbindet sich mit " + board + " …"), 8);
    }

    private void missing() {
        List<String> missing = Device.look(this).missing();
        if (missing.contains("moonlight")) {
            look.add(column, look.card(
                    look.head("Moonlight fehlt"),
                    look.body("Installiere es und kopple es einmal von Hand mit dem Seat."),
                    look.pill("Im Play Store zeigen", () -> go(Device.store()))), 20);
        }
        if (missing.contains("overlay")) {
            LinearLayout card = look.card(
                    look.head(Device.overlay()),
                    look.body("Nur damit lässt Android den Helfer Moonlight öffnen, während das Gerät"
                            + " etwas anderes zeigt. Such in der Liste „Polyseat-Helfer“ und schalte ihn ein."));
            if (isHeldBack()) {
                // Android offers that only after it has refused once.
                look.add(card, look.body("Ist der Schalter grau, tippe ihn trotzdem einmal an. Danach"
                        + " gibt es in der App-Info hinter den drei Punkten oben rechts „Eingeschränkte"
                        + " Einstellungen zulassen“. Damit geht er."), 8);
            }
            look.add(card, look.pills(
                    look.pill("Liste öffnen", () -> go(Device.overlays(this))),
                    look.quiet("App-Info", () -> go(Device.about(this)))), 14);
            look.add(column, card, 20);
        }
        if (missing.contains("battery")) {
            look.add(column, look.card(
                    look.head("Vom Stromsparen ausnehmen"),
                    look.body("Sonst hört der Helfer nichts vom Board, während das Gerät schläft."),
                    look.pill("Ausnehmen", () -> go(Device.battery(this)))), 20);
        }
        if (missing.contains("notify")) {
            look.add(column, look.card(
                    look.head("Benachrichtigung erlauben"),
                    look.body("Daran siehst du, dass der Helfer läuft. Eine andere schickt er nicht."),
                    look.pill("Erlauben", () -> {
                        if (Device.mayAskToNotify(this)) {
                            requestPermissions(new String[] {Manifest.permission.POST_NOTIFICATIONS}, 0);
                        } else {
                            go(Device.notifications(this));
                        }
                    })), 20);
        }
    }

    /** Whether Android holds back switches because this app came as a file and not from a store. */
    private boolean isHeldBack() {
        if (Build.VERSION.SDK_INT < 35) return false;
        try {
            int source = getPackageManager().getInstallSourceInfo(getPackageName()).getPackageSource();
            return source == PackageInstaller.PACKAGE_SOURCE_DOWNLOADED_FILE
                    || source == PackageInstaller.PACKAGE_SOURCE_LOCAL_FILE;
        } catch (PackageManager.NameNotFoundException e) {
            return false;
        }
    }

    private void moonlights() {
        Condition condition = Device.look(this);
        if (condition.used() == null) return;
        LinearLayout card = look.card(look.head("Womit es öffnet"));
        for (String name : Condition.PACKAGES) {
            if (!condition.moonlight.containsKey(name)) continue;
            String text = label(name) + " " + condition.moonlight.get(name);
            if (condition.moonlight.size() == 1) look.add(card, look.body(text), 8);
            else if (name.equals(condition.used())) look.add(card, look.pill("✓  " + text, () -> { }), 14);
            else look.add(card, look.quiet(text, () -> choose(name)), 14);
        }
        look.add(card, look.body("Es muss dort mit dem Seat gekoppelt sein."), 8);
        look.add(column, card, 20);
    }

    private String label(String name) {
        try {
            PackageManager packages = getPackageManager();
            return packages.getApplicationInfo(name, 0).loadLabel(packages).toString();
        } catch (PackageManager.NameNotFoundException e) {
            return name;
        }
    }

    private void samsung() {
        look.add(column, look.card(
                look.head("Nie im Standby"),
                look.body("Samsung legt Apps schlafen, die lange niemand geöffnet hat. Unter Akku →"
                        + " Grenzen der Hintergrundnutzung → „Apps, die nie im Standby sind“ kommt der"
                        + " Helfer über das Plus auf die Liste der Ausnahmen."),
                look.quiet("Liste öffnen", () -> go(Device.neverSleeping()))), 20);
    }

    private void recently() {
        List<String> latest = Device.journal(this).last(lines);
        if (latest.isEmpty()) return;
        LinearLayout card = look.card(look.head("Zuletzt"));
        for (String line : latest) {
            // The file has the year first and the seconds too. Here it should be easy to read.
            TextView view = look.small(line.replaceFirst(
                    "^\\d+-(\\d+)-(\\d+) (\\d+:\\d+):\\d+ ", "$2.$1. $3  "));
            view.setTextIsSelectable(true);
            look.add(card, view, 6);
        }
        // Nobody can get at the file itself.
        if (lines == 6 && latest.size() == 6) {
            look.add(card, look.quiet("Mehr", () -> {
                lines = 100;
                draw();
            }), 14);
        }
        look.add(column, card, 20);
    }

    private void farewell() {
        if (!leaving) {
            look.add(column, look.quiet("Trennen", () -> {
                leaving = true;
                draw();
            }), 24);
            return;
        }
        look.add(column, look.card(
                look.head("Trennen?"),
                look.body("Danach braucht das Gerät einen neuen Link vom Board."),
                look.pills(look.pill("Trennen", this::leave), look.quiet("Abbrechen", () -> {
                    leaving = false;
                    draw();
                }))), 24);
    }

    private static String time(long since) {
        SimpleDateFormat day = new SimpleDateFormat("yyyyMMdd", Locale.ROOT);
        boolean today = day.format(new Date(since)).equals(day.format(new Date()));
        return new SimpleDateFormat(today ? "HH:mm" : "d. MMMM, HH:mm", Locale.GERMANY).format(new Date(since));
    }

    // ------------------------------------------------------- What it does

    /** Connects with what is in the two fields. */
    private void type() {
        if (joining) return;
        // What comes of it stands at the top, and a keyboard covers half of the page.
        getSystemService(InputMethodManager.class).hideSoftInputFromWindow(page.getWindowToken(), 0);
        page.scrollTo(0, 0);
        try {
            join(Invitation.typed(address.getText().toString(), code.getText().toString()));
        } catch (Problem e) {
            trouble = e.getMessage();
            draw();
        }
    }

    private void join(Invitation to) {
        joining = true;
        trouble = null;
        draw();
        Handler main = new Handler(Looper.getMainLooper());
        new Thread(() -> {
            String problem = null;
            try {
                Map<String, Object> joined = new Board(to.board, null).join(to.code);
                Device.store(this).join(to.board, (String) joined.get("key"), (String) joined.get("name"));
            } catch (Problem e) {
                problem = e.getMessage();
            } catch (IOException e) {
                problem = Board.why(e);
                Device.journal(this).add("Verbinden mit " + Invitation.shown(to.board) + ": " + e);
            } catch (Board.Revoked e) {
                problem = "Das Board antwortet anders als erwartet (401)";
            }
            String said = problem;
            main.post(() -> joined(said));
        }, "join").start();
    }

    private void joined(String problem) {
        joining = false;
        trouble = problem;
        if (problem == null) {
            invitation = null;
            address.setText("");
            code.setText("");
            HelperService.start(this);
        }
        draw();
    }

    private void leave() {
        leaving = false;
        HelperService.stop(this);
        try {
            Device.store(this).leave();
            Device.journal(this).add("Getrennt");
        } catch (IOException e) {
            trouble = "Das ließ sich nicht speichern";
        }
        draw();
    }

    private void choose(String moonlight) {
        try {
            Device.store(this).choose(moonlight);
        } catch (IOException e) {
            trouble = "Das ließ sich nicht speichern";
        }
        HelperService.look();
        draw();
    }

    /** Leads to a page of the settings, or to the one about this app if there is no such page. */
    private void go(Intent page) {
        try {
            startActivity(page);
        } catch (ActivityNotFoundException | SecurityException e) {
            startActivity(Device.about(this));
        }
    }
}
