package polyseat.helper;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.Arrays;
import java.util.LinkedHashMap;
import java.util.Map;

/** What has to outlast a restart: the board, the key for it, and which Moonlight to take. */
final class Store {
    private final File file;
    private final Map<String, Object> values = new LinkedHashMap<>();

    Store(File folder) {
        file = new File(folder, "helper.json");
        try {
            values.putAll(Json.read(new String(Files.readAllBytes(file.toPath()), StandardCharsets.UTF_8)));
        } catch (IOException | Problem e) {
            // There is none yet. A damaged one is worth as much.
        }
    }

    /** The address of the board. Still there when the key is not worth anything any more. */
    String board() {
        return text("board");
    }

    /** Good for fetching orders, and for nothing else. It never leaves this file but for the board. */
    String key() {
        return text("key");
    }

    /** What the board calls this device. */
    String name() {
        return text("name");
    }

    /** The package that somebody has decided for. */
    String moonlight() {
        return text("moonlight");
    }

    private synchronized String text(String name) {
        Object value = values.get(name);
        return value instanceof String ? (String) value : null;
    }

    synchronized void join(String board, String key, String name) throws IOException {
        values.put("board", board);
        values.put("key", key);
        values.put("name", name);
        write();
    }

    synchronized void choose(String moonlight) throws IOException {
        values.put("moonlight", moonlight);
        write();
    }

    /** This key is worth nothing any more. Does nothing if another one has taken its place. */
    synchronized void revoke(String key) throws IOException {
        if (values.remove("key", key)) write();
    }

    /** Forgets that there ever was a board. */
    synchronized void leave() throws IOException {
        values.keySet().removeAll(Arrays.asList("board", "key", "name"));
        write();
    }

    /** All of it or nothing, also if the battery is empty in the middle of it. */
    private void write() throws IOException {
        File fresh = new File(file.getPath() + ".new");
        try (FileOutputStream out = new FileOutputStream(fresh)) {
            out.write(Json.write(values).getBytes(StandardCharsets.UTF_8));
            out.getFD().sync();
        }
        if (!fresh.renameTo(file)) throw new IOException("cannot replace " + file);
    }
}
