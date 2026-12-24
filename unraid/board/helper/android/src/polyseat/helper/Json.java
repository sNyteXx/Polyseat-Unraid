package polyseat.helper;

import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

/**
 * As much JSON as the board speaks. Android has a parser of its own, but a forgiving one, and the
 * tests run where there is no Android.
 */
final class Json {
    /** What the board sends is flat. This only keeps nonsense from filling the stack. */
    private static final int DEPTH = 16;

    private final String text;
    private int at;

    private Json(String text) {
        this.text = text;
    }

    /** Reads one object. Numbers become Long if they are whole ones, and Double otherwise. */
    static Map<String, Object> read(String text) throws Problem {
        Json json = new Json(text);
        Object value = json.value(0);
        json.space();
        if (json.at != text.length() || !(value instanceof Map)) throw json.wrong();
        @SuppressWarnings("unchecked")
        Map<String, Object> object = (Map<String, Object>) value;
        return object;
    }

    /** Writes what consists of maps, lists, texts, numbers, and yes or no. */
    static String write(Object value) {
        StringBuilder out = new StringBuilder();
        write(value, out);
        return out.toString();
    }

    private static void write(Object value, StringBuilder out) {
        String comma = "";
        if (value instanceof Map) {
            out.append('{');
            for (Map.Entry<?, ?> entry : ((Map<?, ?>) value).entrySet()) {
                out.append(comma);
                quote(String.valueOf(entry.getKey()), out);
                out.append(':');
                write(entry.getValue(), out);
                comma = ",";
            }
            out.append('}');
        } else if (value instanceof List) {
            out.append('[');
            for (Object item : (List<?>) value) {
                out.append(comma);
                write(item, out);
                comma = ",";
            }
            out.append(']');
        } else if (value instanceof String) {
            quote((String) value, out);
        } else {
            out.append(value);
        }
    }

    private static void quote(String text, StringBuilder out) {
        out.append('"');
        for (char c : text.toCharArray()) {
            if (c == '"' || c == '\\') {
                out.append('\\').append(c);
            } else if (c < ' ') {
                out.append(String.format("\\u%04x", (int) c));
            } else {
                out.append(c);
            }
        }
        out.append('"');
    }

    private Problem wrong() {
        return new Problem("Die Antwort des Boards ist nicht zu verstehen");
    }

    private void space() {
        while (at < text.length() && " \t\r\n".indexOf(text.charAt(at)) >= 0) at++;
    }

    /** The next character that is not a space, without taking it. */
    private char peek() throws Problem {
        space();
        if (at == text.length()) throw wrong();
        return text.charAt(at);
    }

    private boolean take(char wanted) throws Problem {
        if (peek() != wanted) return false;
        at++;
        return true;
    }

    private void need(char wanted) throws Problem {
        if (!take(wanted)) throw wrong();
    }

    private Object value(int depth) throws Problem {
        if (depth > DEPTH) throw wrong();
        switch (peek()) {
            case '{': return object(depth);
            case '[': return list(depth);
            case '"': return string();
            case 't': return word("true", true);
            case 'f': return word("false", false);
            case 'n': return word("null", null);
            default: return number();
        }
    }

    private Object word(String word, Object meaning) throws Problem {
        if (!text.startsWith(word, at)) throw wrong();
        at += word.length();
        return meaning;
    }

    private Map<String, Object> object(int depth) throws Problem {
        Map<String, Object> object = new LinkedHashMap<>();
        need('{');
        if (take('}')) return object;
        do {
            if (peek() != '"') throw wrong();
            String name = string();
            need(':');
            // With two of the same name, everybody who reads it could see something else.
            if (object.containsKey(name)) throw wrong();
            object.put(name, value(depth + 1));
        } while (take(','));
        need('}');
        return object;
    }

    private List<Object> list(int depth) throws Problem {
        List<Object> list = new ArrayList<>();
        need('[');
        if (take(']')) return list;
        do {
            list.add(value(depth + 1));
        } while (take(','));
        need(']');
        return list;
    }

    private String string() throws Problem {
        StringBuilder out = new StringBuilder();
        at++;
        while (at < text.length()) {
            char c = text.charAt(at++);
            if (c == '"') return out.toString();
            if (c < ' ') break;
            if (c == '\\') {
                if (at == text.length()) break;
                c = escaped(text.charAt(at++));
            }
            out.append(c);
        }
        throw wrong();
    }

    private char escaped(char c) throws Problem {
        switch (c) {
            case '"': case '\\': case '/': return c;
            case 'b': return '\b';
            case 'f': return '\f';
            case 'n': return '\n';
            case 'r': return '\r';
            case 't': return '\t';
            case 'u': break;
            default: throw wrong();
        }
        int end = at + 4;
        if (end > text.length() || !text.substring(at, end).matches("[0-9A-Fa-f]{4}")) throw wrong();
        char read = (char) Integer.parseInt(text.substring(at, end), 16);
        at = end;
        return read;
    }

    private Number number() throws Problem {
        int start = at;
        while (at < text.length() && "+-.0123456789Ee".indexOf(text.charAt(at)) >= 0) at++;
        String number = text.substring(start, at);
        if (!number.matches("-?(0|[1-9][0-9]*)([.][0-9]+)?([Ee][+-]?[0-9]+)?")) throw wrong();
        try {
            return Long.valueOf(number);
        } catch (NumberFormatException e) {
            return Double.valueOf(number);
        }
    }
}
