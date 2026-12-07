import { Component, type ErrorInfo, type ReactNode } from "react";

/** Keeps a rendering bug from blanking the whole window; offers a reload instead. */
export class ErrorBoundary extends Component<{ children: ReactNode }, { error: Error | null }> {
  state = { error: null as Error | null };

  static getDerivedStateFromError(error: Error) {
    return { error };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    console.error("Sovereign UI error:", error, info.componentStack);
  }

  render() {
    if (!this.state.error) return this.props.children;
    return (
      <div className="crash">
        <h2>Something went wrong in the interface</h2>
        <p className="muted">
          Running commands and chats in the backend are not affected. Reloading restores the window.
        </p>
        <pre>{String(this.state.error.message || this.state.error)}</pre>
        <button className="primary" onClick={() => window.location.reload()}>
          Reload
        </button>
      </div>
    );
  }
}
