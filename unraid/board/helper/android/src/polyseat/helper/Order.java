package polyseat.helper;

import java.util.Map;
import java.util.regex.Pattern;

/**
 * What the board wants. An order is data: nothing in it is ever run, and what does not look like
 * what it should be does not get as far as Moonlight.
 */
final class Order {
    private static final Pattern ID = Pattern.compile("[A-Za-z0-9_-]{1,64}");
    private static final Pattern UUID =
            Pattern.compile("[0-9A-Fa-f]{8}(-[0-9A-Fa-f]{4}){3}-[0-9A-Fa-f]{12}");
    private static final Pattern APP = Pattern.compile("[^\\p{Cc}]{1,200}");

    final String id;
    /** Show a stream, or go home. */
    final boolean opens;
    /** The host, letter by letter as it was sent: Moonlight looks it up with the case it has. */
    final String uuid;
    final String app;
    final int appId;
    /** Why this cannot be done, in a sentence for the phone. Null if it can be tried. */
    final String problem;

    private Order(Map<String, Object> from) throws Problem {
        id = text(from, "id");
        if (!ID.matcher(id).matches()) {
            throw new Problem("Die Antwort des Boards ist nicht zu verstehen");
        }
        String command = text(from, "cmd");
        opens = command.equals("open");
        // The address in "host" is for the other helpers. Moonlight knows by itself where it is.
        uuid = text(from, "uuid");
        app = text(from, "app");
        // Moonlight makes a signed number of 32 bits of it, and gives up if it cannot.
        Object number = from.get("app_id");
        boolean fits = number instanceof Long && (Long) number == ((Long) number).intValue();
        appId = fits ? ((Long) number).intValue() : 0;

        if (!opens && !command.equals("leave")) {
            problem = "Diesen Auftrag kennt der Helfer nicht. Er sollte neu installiert werden";
        } else if (opens && !UUID.matcher(uuid).matches()) {
            problem = "Das ist keine Kennung eines Hosts";
        } else if (opens && !fits) {
            problem = "Das ist keine Nummer einer App";
        } else if (opens && !APP.matcher(app).matches()) {
            problem = "Das ist kein Name einer App";
        } else {
            problem = null;
        }
    }

    /** Throws if it cannot even be said which order this is. */
    static Order read(String text) throws Problem {
        return new Order(Json.read(text));
    }

    /** For the log. What was not understood has no place there either. */
    @Override
    public String toString() {
        return problem != null ? "Auftrag " + id : opens ? "Öffnen von " + app : "Verlassen";
    }

    private static String text(Map<String, Object> from, String name) {
        Object value = from.get(name);
        return value instanceof String ? (String) value : "";
    }
}
