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

const BASH: &str = r#"
(function_definition name: (word) @name) @definition.function
(command name: (command_name (word) @name)) @reference.call
"#;

impl Lang {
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
            Lang::C => [tree_sitter_c::TAGS_QUERY, EXTRA_C].concat(),
            Lang::Cpp => [tree_sitter_cpp::TAGS_QUERY, EXTRA_CPP].concat(),
            Lang::CSharp => tree_sitter_c_sharp::TAGS_QUERY.to_owned(),
            Lang::Go => tree_sitter_go::TAGS_QUERY.to_owned(),
            Lang::Java => tree_sitter_java::TAGS_QUERY.to_owned(),
            Lang::JavaScript => tree_sitter_javascript::TAGS_QUERY.to_owned(),
            Lang::Python => tree_sitter_python::TAGS_QUERY.to_owned(),
            Lang::Rust => [tree_sitter_rust::TAGS_QUERY, EXTRA_RUST].concat(),
            // TypeScript extends JavaScript: its tags.scm only covers what JavaScript's lacks
            Lang::Tsx | Lang::TypeScript => [
                tree_sitter_javascript::TAGS_QUERY,
                tree_sitter_typescript::TAGS_QUERY,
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
    }
}
