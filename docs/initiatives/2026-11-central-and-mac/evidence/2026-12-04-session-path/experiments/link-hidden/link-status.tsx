// Experiment-only OpenCode TUI plugin: one line in the `prompt.footer.status` slot that shows the
// shim's own link state ("link lost 12 s, catching up"). Driven by the shim, never by the client's
// connection status. Compiled into the harness binary; the plugin loader receives it through a
// one-line runtime module that re-exports `globalThis.__expLinkStatusPlugin` (see experiment.ts).
import { createSignal, Show } from "solid-js";

const [label, setLabel] = createSignal<string | undefined>(undefined);
export const setLinkStatusLabel = (text: string | undefined): void => {
  setLabel(text);
};

export const linkStatusPlugin = {
  id: "exp.link-status",
  setup(context: any): void {
    context.ui.slot({
      append: "prompt.footer.status",
      render: () => (
        <Show when={label()}>
          <box flexShrink={0}>
            <text fg="#f0b429">{label()}</text>
          </box>
        </Show>
      ),
    });
  },
};
