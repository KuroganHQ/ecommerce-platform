/** Codes of Besteron, in the order the server keeps them. Names are brands. */
export const BESTERON_METHODS = {
  EUR: {
    TATRSKBX: "Tatra banka",
    GIBASKBX: "Slovenská sporiteľňa",
    SUBASKBX: "VÚB banka",
    POBNSKBA: "Poštová banka",
    VIAMO: "Viamo",
    QRPAY: "QR Pay",
  },
  CZK: {
    GIBACZPX: "Česká spořitelna",
    KOMBCZPP: "Komerční banka",
    RZBCCZPP: "Raiffeisenbank",
    AGBACZPP: "MONETA Money Bank",
    FIOBCZPP: "Fio banka",
    BACXCZPP: "UniCredit Bank",
    BREXCZPPM: "mBank",
  },
  "EUR, CZK": { CARD: undefined, APPLEPAY: "Apple Pay", GOOGLEPAY: "Google Pay" },
} as const;

export const ticked = (value: string) => value.split(",").filter(Boolean);

export const withTick = (value: string, code: string, on: boolean) =>
  [...ticked(value).filter((other) => other !== code), ...(on ? [code] : [])].join(",");
