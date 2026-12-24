package polyseat.helper;

import android.app.Activity;
import android.content.res.ColorStateList;
import android.graphics.Insets;
import android.graphics.Typeface;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.RippleDrawable;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowInsets;
import android.view.accessibility.AccessibilityNodeInfo;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.TextView;

/** The colours and shapes of the board, for a page that is built anew whenever something changes. */
final class Look {
    static final int CORAL = 0xffff6b57;
    private static final int INK = 0xfff4f1ec;
    /** On something that has the colour of ink. */
    private static final int ON = 0xff141114;
    private static final int DIM = 0xa8f4f1ec;
    private static final int LIFT = 0x11f4f1ec;
    private static final int LIFT2 = 0x1df4f1ec;
    private static final Typeface MEDIUM = Typeface.create("sans-serif-medium", Typeface.NORMAL);

    private final Activity page;

    Look(Activity page) {
        this.page = page;
    }

    int dp(float size) {
        return Math.round(size * page.getResources().getDisplayMetrics().density);
    }

    /** Everything below each other, and not wider than what is easy to read. */
    LinearLayout column() {
        LinearLayout column = new LinearLayout(page) {
            @Override
            protected void onMeasure(int width, int height) {
                int most = Math.min(MeasureSpec.getSize(width), dp(640));
                super.onMeasure(MeasureSpec.makeMeasureSpec(most, MeasureSpec.EXACTLY), height);
            }
        };
        column.setOrientation(LinearLayout.VERTICAL);
        return column;
    }

    /** Keeps what is in {@code view} clear of the bars, the camera and the keyboard. */
    void clear(View view, int margin) {
        view.setOnApplyWindowInsetsListener((v, all) -> {
            Insets in = all.getInsets(WindowInsets.Type.systemBars()
                    | WindowInsets.Type.displayCutout() | WindowInsets.Type.ime());
            int more = dp(margin);
            v.setPadding(in.left + more, in.top + more, in.right + more, in.bottom + more);
            return WindowInsets.CONSUMED;
        });
    }

    TextView title(String text) {
        TextView view = text(text, 30, INK);
        view.setTypeface(MEDIUM);
        view.setAccessibilityHeading(true);
        return view;
    }

    /** The heading of a card. */
    TextView head(String text) {
        TextView view = text(text, 18, INK);
        view.setTypeface(MEDIUM);
        return view;
    }

    TextView body(String text) {
        return text(text, 16, DIM);
    }

    TextView small(String text) {
        return text(text, 13, DIM);
    }

    private TextView text(String text, int size, int color) {
        TextView view = new TextView(page);
        view.setText(text);
        view.setTextSize(size);
        view.setTextColor(color);
        view.setLineSpacing(0, 1.15f);
        // An arrow comes from another font, and would push its line away from the others.
        view.setFallbackLineSpacing(false);
        return view;
    }

    LinearLayout card(View... content) {
        LinearLayout card = new LinearLayout(page);
        card.setOrientation(LinearLayout.VERTICAL);
        card.setBackground(shape(LIFT, 20));
        card.setPadding(dp(20), dp(18), dp(20), dp(18));
        for (View view : content) add(card, view, card.getChildCount() == 0 ? 0 : isPill(view) ? 14 : 8);
        return card;
    }

    /** What has gone wrong with the last thing that was tried. */
    TextView trouble(String text) {
        TextView view = text(text, 16, 0xffffd9bd);
        view.setBackground(shape(0xff3a2317, 18));
        view.setPadding(dp(18), dp(14), dp(18), dp(14));
        view.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
        return view;
    }

    /** Buttons next to each other. The first one is what most people want. */
    LinearLayout pills(TextView... pills) {
        LinearLayout row = new LinearLayout(page);
        for (TextView pill : pills) {
            LinearLayout.LayoutParams place = new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
            place.setMarginEnd(dp(10));
            row.addView(pill, place);
        }
        return row;
    }

    TextView pill(String text, Runnable action) {
        return pill(text, INK, ON, action);
    }

    TextView quiet(String text, Runnable action) {
        return pill(text, LIFT2, INK, action);
    }

    private TextView pill(String text, int back, int front, Runnable action) {
        TextView pill = text(text, 15, front);
        pill.setTypeface(MEDIUM);
        pill.setGravity(Gravity.CENTER);
        pill.setMinHeight(dp(48));
        pill.setPadding(dp(20), dp(8), dp(20), dp(8));
        ColorStateList touched = ColorStateList.valueOf(0x33888888);
        pill.setBackground(new RippleDrawable(touched, shape(back, 99), null));
        // Another app could lie on top and make this look like something else.
        pill.setFilterTouchesWhenObscured(true);
        pill.setAccessibilityDelegate(new View.AccessibilityDelegate() {
            @Override
            public void onInitializeAccessibilityNodeInfo(
                    View host, AccessibilityNodeInfo info) {
                super.onInitializeAccessibilityNodeInfo(host, info);
                info.setClassName("android.widget.Button");
            }
        });
        pill.setOnClickListener(view -> action.run());
        return pill;
    }

    EditText field(String hint, int type) {
        EditText field = new EditText(page);
        field.setHint(hint);
        field.setInputType(type);
        field.setTextSize(17);
        field.setTextColor(INK);
        field.setHintTextColor(DIM);
        field.setBackground(shape(LIFT2, 14));
        field.setPadding(dp(16), dp(12), dp(16), dp(12));
        field.setMinHeight(dp(52));
        field.setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO);
        return field;
    }

    private static boolean isPill(View view) {
        return view.getBackground() instanceof RippleDrawable;
    }

    void add(LinearLayout column, View view, int gap) {
        LinearLayout.LayoutParams place = new LinearLayout.LayoutParams(
                isPill(view) ? ViewGroup.LayoutParams.WRAP_CONTENT : ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT);
        place.topMargin = dp(gap);
        // A field is kept, with what was typed into it, while everything around it is built anew.
        if (view.getParent() != null) ((ViewGroup) view.getParent()).removeView(view);
        column.addView(view, place);
    }

    private Drawable shape(int color, int radius) {
        GradientDrawable shape = new GradientDrawable();
        shape.setColor(color);
        shape.setCornerRadius(dp(radius));
        return shape;
    }
}
