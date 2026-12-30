// The drawings of the pairing emoji, generated into i18n/.
interface Pictures {
  pictures: { index: number; emoji: string; d: string }[];
}

const files = import.meta.glob<Pictures>('$i18n/pictures/pictures.json', {
  eager: true,
  import: 'default',
});

const plain = (emoji: string) => emoji.replaceAll('\uFE0F', '');

const byEmoji = new Map(
  Object.values(files)
    .flatMap((file) => file.pictures)
    .map(({ index, emoji, d }) => [plain(emoji), { index, d }]),
);

export function find(emoji: string): { index: number; d: string } | null {
  return byEmoji.get(plain(emoji)) ?? null;
}
