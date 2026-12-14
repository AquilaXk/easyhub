// Monaco internal ESM modules that ship without TypeScript declarations.
declare module 'monaco-editor/esm/vs/platform/contextkey/common/contextkey.js' {
  export interface ContextKeyExpression {
    readonly type?: number;
  }
  export const ContextKeyExpr: {
    false(): ContextKeyExpression;
    has(key: string): ContextKeyExpression;
  };
}

declare module 'monaco-editor/esm/vs/platform/actions/common/actions.js' {
  import type { ContextKeyExpression } from 'monaco-editor/esm/vs/platform/contextkey/common/contextkey.js';
  export const MenuId: {
    readonly EditorContext: unknown;
    readonly EditorContextPeek: unknown;
  };
  export interface MenuItemAction {
    group?: string;
    order?: number;
    when?: ContextKeyExpression;
    command: {
      id: string;
      title: string;
      precondition?: ContextKeyExpression;
    };
  }
  export const MenuRegistry: {
    getMenuItems(id: unknown): Array<MenuItemAction | { submenu: unknown }>;
    appendMenuItem(id: unknown, item: MenuItemAction): { dispose(): void };
  };
}

declare module 'monaco-editor/esm/vs/editor/common/services/editorWorker.js' {
  export const IEditorWorkerService: unique symbol;
}

declare module 'monaco-editor/esm/vs/editor/standalone/browser/standaloneServices.js' {
  export const StandaloneServices: {
    get(serviceId: unknown): unknown;
  };
}
