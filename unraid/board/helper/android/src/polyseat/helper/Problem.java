package polyseat.helper;

/** Something that did not work, in a German sentence that is fit for a screen. */
final class Problem extends Exception {
    private static final long serialVersionUID = 1;

    Problem(String sentence) {
        super(sentence);
    }
}
