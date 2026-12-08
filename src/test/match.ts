// Text matchers for markup that splits text into styled pieces.
import type { MatcherFunction } from "@testing-library/react";

/** A command shown in a <pre>, whatever syntax-color spans it is split into. */
export const command =
  (text: string): MatcherFunction =>
  (_content, el) =>
    el?.tagName === "PRE" && el.textContent === text;
