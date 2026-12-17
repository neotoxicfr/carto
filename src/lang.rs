//! Languages carto reads: grammar, file extensions, and the tag query that finds definitions and calls.
//!
//! Each grammar ships a `tags.scm` (definitions and references) used as is; `EXTRA_*` adds what it lacks
//! (calls in C and C++, scoped calls in Rust, everything in Bash).

use tree_sitter::{Language, Query};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lang {
    Bash,
    C,
    Cpp,
    CSharp,
    Go,
    Java,
    JavaScript,
    Python,
    Rust,
    Tsx,
    TypeScript,
}

pub const ALL: [Lang; 11] = [
    Lang::Bash,
    Lang::C,
    Lang::Cpp,
    Lang::CSharp,
    Lang::Go,
    Lang::Java,
    Lang::JavaScript,
    Lang::Python,
    Lang::Rust,
    Lang::Tsx,
    Lang::TypeScript,
];

const EXTRA_C: &str = r#"
(call_expression function: (identifier) @name) @reference.call
(call_expression function: (field_expression field: (field_identifier) @name)) @reference.call
"#;

const EXTRA_CPP: &str = r#"
(call_expression function: (identifier) @name) @reference.call
(call_expression function: (field_expression field: (field_identifier) @name)) @reference.call
(call_expression function: (qualified_identifier name: (identifier) @name)) @reference.call
(call_expression function: (template_function name: (identifier) @name)) @reference.call
(call_expression function: (qualified_identifier name: (template_function name: (identifier) @name))) @reference.call
(new_expression type: (type_identifier) @name) @reference.class
"#;

const EXTRA_RUST: &str = r#"
(call_expression function: (scoped_identifier name: (identifier) @name)) @reference.call
(call_expression function: (generic_function function: (identifier) @name)) @reference.call
(call_expression function: (generic_function function: (scoped_identifier name: (identifier) @name))) @reference.call
; C functions declared for Rust: a declaration, the link's sign, never a definition
(foreign_mod_item (declaration_list (function_signature_item name: (identifier) @name) @definition.foreign))
; inside a macro's arguments (assert!, format!, vec! ...) the code is only tokens: a name followed by (...)
(token_tree (identifier) @name . (token_tree)) @reference.call
"#;

// A function named where a value goes: thread entries, callbacks, handler tables (`CreateThread(.., f, ..)`,
// `{ "name", f }`, `ops.read = f`). A name the file also declares as a variable or parameter (`@local`) is
// not taken for a function.
const CALLBACK_C: &str = r#"
(parameter_declaration declarator: (identifier) @local)
(parameter_declaration declarator: (pointer_declarator declarator: (identifier) @local))
(init_declarator declarator: (identifier) @local)
(init_declarator declarator: (pointer_declarator declarator: (identifier) @local))
(declaration declarator: (identifier) @local)
(array_declarator declarator: (identifier) @local)
(enumerator name: (identifier) @local)
(preproc_def name: (identifier) @local)
(argument_list (identifier) @name) @reference.callback
(argument_list (pointer_expression argument: (identifier) @name)) @reference.callback
(initializer_list (identifier) @name) @reference.callback
(initializer_pair value: (identifier) @name) @reference.callback
(assignment_expression right: (identifier) @name) @reference.callback
(init_declarator value: (identifier) @name) @reference.callback
(return_statement (identifier) @name) @reference.callback
(cast_expression value: (identifier) @name) @reference.callback
(initializer_list (pointer_expression argument: (identifier) @name)) @reference.callback
(conditional_expression consequence: (identifier) @name) @reference.callback
(conditional_expression alternative: (identifier) @name) @reference.callback
"#;

const CALLBACK_RUST: &str = r#"
(let_declaration pattern: (identifier) @local)
(parameter pattern: (identifier) @local)
(closure_parameters (identifier) @local)
(tuple_pattern (identifier) @local)
(for_expression pattern: (identifier) @local)
(tuple_struct_pattern (identifier) @local)
(field_pattern (shorthand_field_identifier) @local)
(field_pattern pattern: (identifier) @local)
(arguments (identifier) @name) @reference.callback
(arguments (scoped_identifier name: (identifier) @name) @reference.callback)
(field_initializer value: (identifier) @name) @reference.callback
(let_declaration value: (identifier) @name) @reference.callback
(assignment_expression right: (identifier) @name) @reference.callback
(array_expression (identifier) @name) @reference.callback
(tuple_expression (identifier) @name) @reference.callback
(return_expression (identifier) @name) @reference.callback
(static_item value: (identifier) @name) @reference.callback
(const_item value: (identifier) @name) @reference.callback
"#;

const CALLBACK_GO: &str = r#"
(parameter_declaration name: (identifier) @local)
(short_var_declaration left: (expression_list (identifier) @local))
(var_spec name: (identifier) @local)
(const_spec name: (identifier) @local)
(range_clause left: (expression_list (identifier) @local))
(argument_list (identifier) @name) @reference.callback
(keyed_element (literal_element (identifier) @name)) @reference.callback
(literal_value (literal_element (identifier) @name)) @reference.callback
(short_var_declaration right: (expression_list (identifier) @name)) @reference.callback
(var_spec value: (expression_list (identifier) @name)) @reference.callback
(assignment_statement right: (expression_list (identifier) @name)) @reference.callback
(return_statement (expression_list (identifier) @name)) @reference.callback
"#;

const CALLBACK_PYTHON: &str = r#"
(parameters (identifier) @local)
(default_parameter name: (identifier) @local)
(assignment left: (identifier) @local)
(for_statement left: (identifier) @local)
(pattern_list (identifier) @local)
(tuple_pattern (identifier) @local)
(argument_list (identifier) @name) @reference.callback
(keyword_argument value: (identifier) @name) @reference.callback
(keyword_argument value: (attribute attribute: (identifier) @name)) @reference.callback
(assignment right: (identifier) @name) @reference.callback
(list (identifier) @name) @reference.callback
(tuple (identifier) @name) @reference.callback
(set (identifier) @name) @reference.callback
(pair value: (identifier) @name) @reference.callback
(return_statement (identifier) @name) @reference.callback
"#;

const CALLBACK_JS: &str = r#"
(variable_declarator name: (identifier) @local)
(shorthand_property_identifier_pattern) @local
(pair_pattern value: (identifier) @local)
(array_pattern (identifier) @local)
(arguments (identifier) @name) @reference.callback
(arguments (member_expression object: (this) property: (property_identifier) @name)) @reference.callback
(pair value: (identifier) @name) @reference.callback
(assignment_expression right: (identifier) @name) @reference.callback
(variable_declarator value: (identifier) @name) @reference.callback
(array (identifier) @name) @reference.callback
(return_statement (identifier) @name) @reference.callback
"#;

// C++'s references and range-for variables
const LOCAL_CPP: &str = r#"
(reference_declarator (identifier) @local)
(for_range_loop declarator: (identifier) @local)
(field_declaration declarator: (field_identifier) @local)
"#;

// JavaScript's parameters are bare identifiers; TypeScript wraps them (`required_parameter`)
const LOCAL_JS: &str = "(formal_parameters (identifier) @local)\n";

const CALLBACK_TS: &str = r#"
(required_parameter (identifier) @local)
(optional_parameter (identifier) @local)
"#;

const CALLBACK_JAVA: &str = r#"
(variable_declarator name: (identifier) @local)
(formal_parameter name: (identifier) @local)
(method_reference (identifier) @name .) @reference.callback
"#;

const CALLBACK_CSHARP: &str = r#"
(variable_declarator (identifier) @local)
(parameter name: (identifier) @local)
(argument (identifier) @name) @reference.callback
"#;

const BASH: &str = r#"
(function_definition name: (word) @name) @definition.function
(command name: (command_name (word) @name)) @reference.call
"#;

impl Lang {
    /// The language a script's `#!` line names (`#!/usr/bin/env bash`, `#!/usr/bin/python3`, `#!/usr/bin/env -S node`).
    pub fn of_shebang(head: &[u8]) -> Option<Lang> {
        let line = head.strip_prefix(b"#!")?.split(|&b| b == b'\n').next()?;
        let line = String::from_utf8_lossy(line);
        let mut words = line
            .split_whitespace()
            .map(|w| w.rsplit('/').next().unwrap_or(w));
        let mut prog = words.next()?;
        while prog == "env" || prog.starts_with('-') {
            prog = words.next()?;
        }
        let prog = prog.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
        Some(match prog {
            "sh" | "bash" | "dash" | "ksh" | "zsh" => Lang::Bash,
            "python" | "pypy" => Lang::Python,
            "node" | "nodejs" => Lang::JavaScript,
            _ => return None,
        })
    }

    /// The language of a file name, by extension; `None` for anything carto does not read.
    pub fn of(path: &str) -> Option<Lang> {
        let ext = path.rsplit_once('.')?.1.to_ascii_lowercase();
        Some(match ext.as_str() {
            "sh" | "bash" => Lang::Bash,
            "c" => Lang::C,
            // .h is read as C++: the C++ grammar parses C headers, the C grammar fails on C++ ones
            "h" | "hh" | "hpp" | "hxx" | "cc" | "cpp" | "cxx" | "c++" | "inl" | "ipp" => Lang::Cpp,
            "cs" => Lang::CSharp,
            "go" => Lang::Go,
            "java" => Lang::Java,
            "js" | "mjs" | "cjs" | "jsx" => Lang::JavaScript,
            "py" | "pyi" => Lang::Python,
            "rs" => Lang::Rust,
            "tsx" => Lang::Tsx,
            "ts" | "mts" | "cts" => Lang::TypeScript,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Lang::Bash => "bash",
            Lang::C => "c",
            Lang::Cpp => "cpp",
            Lang::CSharp => "csharp",
            Lang::Go => "go",
            Lang::Java => "java",
            Lang::JavaScript => "javascript",
            Lang::Python => "python",
            Lang::Rust => "rust",
            Lang::Tsx => "tsx",
            Lang::TypeScript => "typescript",
        }
    }

    pub fn grammar(self) -> Language {
        match self {
            Lang::Bash => tree_sitter_bash::LANGUAGE.into(),
            Lang::C => tree_sitter_c::LANGUAGE.into(),
            Lang::Cpp => tree_sitter_cpp::LANGUAGE.into(),
            Lang::CSharp => tree_sitter_c_sharp::LANGUAGE.into(),
            Lang::Go => tree_sitter_go::LANGUAGE.into(),
            Lang::Java => tree_sitter_java::LANGUAGE.into(),
            Lang::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
            Lang::Python => tree_sitter_python::LANGUAGE.into(),
            Lang::Rust => tree_sitter_rust::LANGUAGE.into(),
            Lang::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
            Lang::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        }
    }

    /// The tag query source: the grammar's own `tags.scm` plus carto's additions.
    pub fn query_source(self) -> String {
        match self {
            Lang::Bash => BASH.to_owned(),
            Lang::C => [tree_sitter_c::TAGS_QUERY, EXTRA_C, CALLBACK_C].concat(),
            Lang::Cpp => [
                tree_sitter_cpp::TAGS_QUERY,
                EXTRA_CPP,
                CALLBACK_C,
                LOCAL_CPP,
            ]
            .concat(),
            Lang::CSharp => [tree_sitter_c_sharp::TAGS_QUERY, CALLBACK_CSHARP].concat(),
            Lang::Go => [tree_sitter_go::TAGS_QUERY, CALLBACK_GO].concat(),
            Lang::Java => [tree_sitter_java::TAGS_QUERY, CALLBACK_JAVA].concat(),
            Lang::JavaScript => {
                [tree_sitter_javascript::TAGS_QUERY, CALLBACK_JS, LOCAL_JS].concat()
            }
            Lang::Python => [tree_sitter_python::TAGS_QUERY, CALLBACK_PYTHON].concat(),
            Lang::Rust => [tree_sitter_rust::TAGS_QUERY, EXTRA_RUST, CALLBACK_RUST].concat(),
            // TypeScript extends JavaScript: its tags.scm only covers what JavaScript's lacks
            Lang::Tsx | Lang::TypeScript => [
                tree_sitter_javascript::TAGS_QUERY,
                tree_sitter_typescript::TAGS_QUERY,
                CALLBACK_JS,
                CALLBACK_TS,
            ]
            .concat(),
        }
    }

    pub fn query(self) -> anyhow::Result<Query> {
        Query::new(&self.grammar(), &self.query_source())
            .map_err(|e| anyhow::anyhow!("{} tag query: {e}", self.name()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_query_compiles() {
        for l in ALL {
            l.query().unwrap();
        }
    }

    #[test]
    fn extensions() {
        assert_eq!(Lang::of("a/b.RS"), Some(Lang::Rust));
        assert_eq!(Lang::of("x.h"), Some(Lang::Cpp));
        assert_eq!(Lang::of("README.md"), None);
        assert_eq!(Lang::of("Makefile"), None);
        assert_eq!(
            Lang::of_shebang(b"#!/usr/bin/env bash\nx"),
            Some(Lang::Bash)
        );
        assert_eq!(
            Lang::of_shebang(b"#!/usr/bin/python3.12 -u\n"),
            Some(Lang::Python)
        );
        assert_eq!(
            Lang::of_shebang(b"#!/usr/bin/env -S node --x"),
            Some(Lang::JavaScript)
        );
        assert_eq!(Lang::of_shebang(b"#!/usr/bin/perl"), None);
        assert_eq!(Lang::of_shebang(b"all: x"), None);
    }
}
