# Interface pieces

Parts and tokens (`app.css`); screens are built from them.

- At most one filled button per screen; no button is red.
- Only the `--hf-*` colours; no shadows, gradients or cards.
- Type comes from the `--hf-say` ... `--hf-note` roles and grows with the system's size.
- Targets at least 48 px; rows at least 56; no fixed heights.
- Each part is one focusable element where it acts, with a 3 px `sky` ring.
- Never colour alone: pair it with words.
- No icon without text, or without a label for screen readers.
- Sentences are never truncated.
- One live region per screen (Home's sentence); no `role="status"` or `alert` beside it.
- A dialog gives the focus back to what opened it; `e2e/a11y.spec.ts` checks each screen.
- Nothing loops; reduced motion makes every change instant.
- Texts come from `i18n/`, never from code.
