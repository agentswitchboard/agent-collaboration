// Sensitivity run for V2 only: the newest item's text is about 235 KB (the largest item measured), replaced
// 363 times a second. The new row is built before the timer starts, so only the view's work is timed.
// Usage: bun run-big.ts <hand|sqlite|tsdb|ivm> <seconds>
import { makeItems, stats, type Item } from './common'
import { handV2 } from './impl-hand'
import { sqliteV2 } from './impl-sqlite'
import { tsdbV2 } from './impl-tsdb'
import { ivmV2 } from './impl-ivm'

const [impl, secondsArg] = process.argv.slice(2)
const seconds = Number(secondsArg ?? 10)
const items = makeItems(10_206)
const v = ({ hand: handV2, sqlite: sqliteV2, tsdb: tsdbV2, ivm: ivmV2 } as any)[impl](20)
v.load(items)
const base = 'x'.repeat(235 * 1024 - 16)
let newest: Item = items[items.length - 1]
const samples: number[] = []
const t0 = performance.now(); let done = 0
await new Promise<void>((resolve) => {
  const tick = setInterval(() => {
    const at = Math.min((performance.now() - t0) / 1000, seconds)
    while (done < Math.floor(at * 363)) {
      const next = { ...newest, text: (base + '#' + done).normalize() } // flattened string, built untimed
      const a = performance.now(); v.update(next); samples.push(performance.now() - a)
      newest = next; done++
    }
    if (at >= seconds) { clearInterval(tick); resolve() }
  }, 5)
})
const w = v.window()
console.log(JSON.stringify({ view: 'v2-235KB', impl, ...stats(samples), correct: w[0].text === newest.text }))
process.exit(0)
