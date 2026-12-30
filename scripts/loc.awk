# Prints the number of product lines of one Rust file: non-blank, non-comment,
# without blocks that follow #[cfg(test)] (mod, pub mod, pub(crate) mod ...).
/^[[:space:]]*#\[cfg\(test\)\]/ { pend = 1; next }
pend && /^[[:space:]]*(pub(\([a-z]+\))? )?mod [a-z_0-9]+ *\{/ { skip = 1; depth = 0; pend = 0 }
pend && /^[[:space:]]*(pub(\([a-z]+\))? )?mod [a-z_0-9]+;/ { pend = 0; next }
{ if (pend && !skip && $0 !~ /^[[:space:]]*#\[/) pend = 0 }
skip { n = gsub(/\{/, "{"); m = gsub(/\}/, "}"); depth += n - m; if (depth <= 0) skip = 0; next }
/^[[:space:]]*$/ { next }
/^[[:space:]]*\/\// { next }
{ c++ }
END { print c + 0 }
