export const MENU = { coffee: 350, tea: 300, cake: 425 };

/** Total in cents. Orders of 2000 or more get 10% off. */
export function total(order) {
  const sum = Object.entries(order).reduce((cents, [item, count]) => cents + MENU[item] * count, 0);
  return sum > 2000 ? Math.round(sum * 0.9) : sum;
}

export function format(cents) {
  return `$${(cents / 100).toFixed(2)}`;
}
