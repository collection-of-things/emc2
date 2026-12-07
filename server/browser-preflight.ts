import { browserAccess, browserConfiguration } from "./browser-access.js";

// Imported before storage: invalid browser setup must not open or create a store.
const configuration = process.env.MAIL_DESKTOP_TOKEN ? undefined : browserConfiguration(process.env);
export const browserGate = configuration && browserAccess(configuration.password, configuration.origin);
export const desktopPhoneGate = process.env.MAIL_DESKTOP_TOKEN && process.env.MAIL_DESKTOP_PHONE_ACCESS === "1"
  ? browserAccess(undefined, process.env.APP_URL || "http://127.0.0.1:32145", Date.now, "emc2_desktop") : undefined;

export const browserPort = configuration?.port || 3001;
