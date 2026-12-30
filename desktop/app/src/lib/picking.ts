let open = false;

/** One system file dialog at a time: what asks for another while it is up gets `none`. */
export async function picking<T>(pick: () => Promise<T>, none: T): Promise<T> {
  if (open) return none;
  open = true;
  try {
    return await pick();
  } finally {
    open = false;
  }
}
