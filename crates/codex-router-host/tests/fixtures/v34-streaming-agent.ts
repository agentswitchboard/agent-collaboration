import { once } from "node:events";
import { createConnection } from "node:net";
import { createInterface } from "node:readline";
import { AcpExchange } from "../../../../verification/fixtures/acp-exchange.ts";
import { requireArgument } from "../../../../verification/fixtures/acp-stdio.ts";

// The Host owns stdin. Losing it must also tear down the test control connection.
process.stdin.once("end", () => process.exit(0));
const agent = new AcpExchange();
await agent.initialize("v34-streaming-agent", {
  agentCapabilities: { loadSession: true, sessionCapabilities: { close: {} } },
});
await agent.newSession();
await agent.read("session/prompt");
function chunk(text: string): void {
  agent.update({ sessionUpdate: "agent_message_chunk", content: { type: "text", text } });
}
// This connection belongs to the agent, independent of the Host control stream.
// The parent sees EOF when the OS closes the agent's descriptors on exit.
const alive = createConnection(requireArgument(3));
await once(alive, "connect");
chunk("first-interval ");
const control = createConnection(requireArgument(2));
await once(control, "connect");
control.write(`${process.pid}\n`);
for await (const step of createInterface({ input: control })) {
  if (step === "step2") chunk("second-interval ");
  else if (step === "extra") chunk("third-interval ");
  else if (step === "step3") chunk("unsaved-tail");
  else throw new Error("unknown draft step");
}
// Keep the ACP prompt open until the Host dies, even after the controller goes away.
await agent.drain();
