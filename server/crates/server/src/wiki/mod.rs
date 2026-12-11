//! Вики-адаптеры: git-клон (ff-only push) и GitHub Contents REST.

mod append;
mod github_wiki;
mod gitwiki;
mod tarball_grep;
mod witness;

pub(crate) use append::append_to;
pub(crate) use github_wiki::encode_path;
pub use github_wiki::GitHubWiki;
pub use gitwiki::GitWikiWriter;
