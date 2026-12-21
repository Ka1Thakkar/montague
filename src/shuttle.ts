/// The fastest J/K/L speed either way; the player caps it there too.
export const MAX_SHUTTLE = 8;

/// The speed J (`direction` -1) or L (1) asks for: normal speed that way,
/// or twice the current speed when already going that way.
export function nextShuttleRate(playing: boolean, rate: number, direction: 1 | -1): number {
  const same = playing && Math.sign(rate) === direction;
  return same ? Math.min(Math.abs(rate) * 2, MAX_SHUTTLE) * direction : direction;
}
