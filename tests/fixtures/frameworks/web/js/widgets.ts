import { WidgetType } from "@codemirror/view";
import * as ts from "typescript";
import { Local } from "./local";
export class Spacer extends WidgetType { toDOM() { return null; } }
export class Host implements ts.LanguageServiceHost { getScriptKind() { return 0; } }
export class Mine extends Local { unusedOwn() { return 1; } }
