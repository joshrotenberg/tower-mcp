// Loaded into BOTH the original and the port (`node --import`, see original.json / port.json) so that the
// two things this server takes from chance or from the wall clock are the same in every run:
// - Math.random: toggle-simulated-logging sends one of eight messages picked with it. One of them is
//   spelled "Alert level-message" upstream, the other seven "<Level>-level message"; a recording that
//   never drew the odd one excused only "<anything> message", and the replay failed whenever a server
//   drew it (2 of 21 runs). Here Math.random is a fixed-seed generator (mulberry32), so both servers draw
//   the same messages in the same order and the text is compared whole.
// - the wall clock: the dynamic resources print `new Date().toLocaleTimeString()`. Two recordings seconds
//   apart agree on "AM" (and on how long the text is, which decides the base64 padding of the blob
//   resources), so a recording made before noon stopped matching after noon. `Date.now()` and
//   `new Date()` answer one fixed instant. `new Date(value)` and timers are untouched.
// What this costs: nothing shows that two calls draw or read the clock separately, and a difference in how
// often the two servers call Math.random would show as a different message.
let state = 0x2545f491
Math.random = () => {
  state = (state + 0x6d2b79f5) | 0
  let t = Math.imul(state ^ (state >>> 15), 1 | state)
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296
}

const RealDate = Date
const FIXED = RealDate.UTC(2026, 0, 2, 15, 4, 5)
globalThis.Date = new Proxy(RealDate, {
  construct: (target, args, newTarget) => Reflect.construct(target, args.length ? args : [FIXED], newTarget),
  apply: () => new RealDate(FIXED).toString(),
  get: (target, key, receiver) => (key === 'now' ? () => FIXED : Reflect.get(target, key, receiver)),
})
