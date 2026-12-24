package polyseat.helper;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.text.SimpleDateFormat;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.Date;
import java.util.List;
import java.util.Locale;

/**
 * A line for every order and for every change of the connection. It begins anew at 100 KB and keeps
 * the one before.
 */
final class Journal {
    private static final int FULL = 100 * 1024;

    private final File file;

    Journal(File folder) {
        file = new File(folder, "helper.log");
    }

    synchronized void add(String text) {
        String time = new SimpleDateFormat("yyyy-MM-dd HH:mm:ss", Locale.ROOT).format(new Date());
        String line = time + " " + text.replaceAll("\\s+", " ") + "\n";
        if (file.length() > FULL) file.renameTo(new File(file.getPath() + ".old"));
        try (OutputStream out = new FileOutputStream(file, true)) {
            out.write(line.getBytes(StandardCharsets.UTF_8));
        } catch (IOException e) {
            // A full disk is no reason to stop working, and there is nobody to tell.
        }
    }

    /** The last lines, the latest one first. */
    synchronized List<String> last(int count) {
        String all;
        try {
            all = new String(Files.readAllBytes(file.toPath()), StandardCharsets.UTF_8);
        } catch (IOException e) {
            return new ArrayList<>();
        }
        List<String> lines = Arrays.asList(all.split("\n"));
        lines = new ArrayList<>(lines.subList(Math.max(0, lines.size() - count), lines.size()));
        Collections.reverse(lines);
        return lines;
    }
}
