package polyseat.helper;

import java.io.UnsupportedEncodingException;
import java.net.URLDecoder;
import java.util.HashMap;
import java.util.Locale;
import java.util.Map;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/**
 * Which board to connect to, and the code that it wants to see. Comes with a link that any page on
 * the web can offer, or is typed by hand.
 */
final class Invitation {
    private static final Pattern LINK = Pattern.compile("polyseat://join/?\\?([^#]*)");
    private static final Pattern BOARD =
            Pattern.compile("https://([a-z0-9]([a-z0-9.-]{0,251}[a-z0-9])?)(:([0-9]{1,5}))?");

    /** https, a name, and a port unless it is the usual one. */
    final String board;
    /** Eight capital letters or digits. */
    final String code;

    private Invitation(String board, String code) throws Problem {
        Matcher address = BOARD.matcher(board);
        if (!address.matches() || !isPort(address.group(4))) {
            throw new Problem("Das ist keine Adresse eines Boards");
        }
        this.board = board;
        // On paper it may have a dash in the middle.
        this.code = code.replaceAll("[\\s-]", "").toUpperCase(Locale.ROOT);
        if (!this.code.matches("[A-Z0-9]{8}")) {
            throw new Problem("Der Code hat acht Buchstaben oder Ziffern");
        }
    }

    static Invitation link(String link) throws Problem {
        Matcher parts = LINK.matcher(link);
        if (link.length() > 1000 || !parts.matches()) throw broken();
        Map<String, String> values = new HashMap<>();
        for (String pair : parts.group(1).split("&")) {
            String[] both = pair.split("=", 2);
            // Two boards in one link, and nobody could say which one was meant.
            if (both.length == 2 && values.put(both[0], decoded(both[1])) != null) throw broken();
        }
        if (!values.containsKey("board") || !values.containsKey("code")) throw broken();
        return new Invitation(lower(values.get("board")), values.get("code"));
    }

    /** What somebody has typed. The address may be the one of a page of the board. */
    static Invitation typed(String address, String code) throws Problem {
        String board = lower(address.trim());
        if (board.startsWith("http://")) {
            throw new Problem("Die Adresse muss mit https:// anfangen");
        }
        if (!board.startsWith("https://")) board = "https://" + board;
        int path = board.indexOf('/', "https://".length());
        return new Invitation(path < 0 ? board : board.substring(0, path), code);
    }

    /** The address as people say it. */
    static String shown(String board) {
        return board.substring("https://".length());
    }

    private static boolean isPort(String port) {
        return port == null || Integer.parseInt(port) >= 1 && Integer.parseInt(port) <= 65535;
    }

    private static String lower(String address) {
        return address.toLowerCase(Locale.ROOT);
    }

    private static String decoded(String value) throws Problem {
        try {
            return URLDecoder.decode(value, "UTF-8");
        } catch (IllegalArgumentException | UnsupportedEncodingException e) {
            throw broken();
        }
    }

    private static Problem broken() {
        return new Problem("Dieser Link ist nicht vollständig. Das Board zeigt ihn noch einmal");
    }
}
