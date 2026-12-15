// Unmount rendered components between tests (Testing Library auto-cleanup needs globals).
import { cleanup } from "@testing-library/react";
import { afterEach } from "vitest";

afterEach(() => cleanup());
