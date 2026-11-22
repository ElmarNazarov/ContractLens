import type { ReactNode } from "react";
import "./globals.css";
import { Chrome } from "./chrome";

export const metadata = { title: "ContractLens", description: "Verify typed data mappings" };

export default function RootLayout({ children }: { children: ReactNode }) {
  return (
    <html lang="en">
      <body>
        <Chrome>{children}</Chrome>
      </body>
    </html>
  );
}
