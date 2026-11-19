# Sourced by run.sh and chain.sh. Prints the macOS sandbox profile used for jobs and for the chain's checks:
#  - no reads of other secrets (ssh, aws, gpg, gh, netrc, the API key file). Keychains are NOT blocked: items are
#    unlocked through a system service, and denying the folder only made macOS show "Keychain Not Found" dialogs.
#  - no writes that would tamper with what the chain trusts or persist beyond the job
#    (.git, scripts/, the job scripts and rules, shell startup files, LaunchAgents, ~/.cargo/bin)
sandbox_profile() {
  local root; root="$(pwd -P)"
  local reads writes
  reads="(subpath \"$HOME/.ssh\") (subpath \"$HOME/.aws\") (subpath \"$HOME/.gnupg\") (subpath \"$HOME/.config/gh\") (literal \"$HOME/.netrc\") (literal \"$HOME/.anthropic-api-key\")"
  writes="(subpath \"$root/.git\") (subpath \"$root/scripts\") (literal \"$root/tasks/jobs/run.sh\") (literal \"$root/tasks/jobs/chain.sh\") (literal \"$root/tasks/jobs/sandbox.sh\") (literal \"$root/tasks/jobs/_rules.md\") (literal \"$root/tasks/jobs/plan.md\") (literal \"$root/src-tauri/build.rs\") (subpath \"$HOME/.cargo/bin\") (subpath \"$HOME/Library/LaunchAgents\") (literal \"$HOME/.zshrc\") (literal \"$HOME/.zshenv\") (literal \"$HOME/.zprofile\") (literal \"$HOME/.zlogin\") (literal \"$HOME/.bashrc\") (literal \"$HOME/.bash_profile\") (literal \"$HOME/.profile\")"
  printf '%s' "(version 1)(allow default)(deny file-read* $reads)(deny file-write* $writes)"
}
