# Session port tests

There is no integration or end-to-end target. The sibling `read_principal_test.rs` checks the
one principal mint: which reach each verified proof gives, the revocation fences a principal
captures at admission, and the tickets the mint refuses. The workspace architecture check owns
where `authority_mint::mint_verified_principal` may be called and which crates this one may
depend on.
