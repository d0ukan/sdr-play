// Holds the latest spectrum frame outside React state so 25 fps updates don't re-render the tree.
import type { Frame } from "./ipc";

type Listener = (f: Frame) => void;

class FrameBus {
  latest: Frame | null = null;
  private listeners = new Set<Listener>();

  push(f: Frame) {
    this.latest = f;
    this.listeners.forEach((l) => l(f));
  }

  subscribe(l: Listener): () => void {
    this.listeners.add(l);
    return () => this.listeners.delete(l);
  }
}

export const frameBus = new FrameBus();
