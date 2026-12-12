    *'"doc","--offline","--locked","--workspace","--all-features","--lib"]'*)
        # The caller reads the HTML from the host side of the writable grant.
        scratch=$(printf '%s\n' "$request" |
            sed -n 's|.*"source":"\([^"]*\)","destination":"/workspace/scratch","access":"read-write","purpose":"scratch".*|\1|p')
        if [ ! -d "$scratch" ]; then
            printf 'missing writable scratch grant for fixture Rustdoc\n' >&2
            exit 1
        fi
        mkdir -p -- "$scratch/target/doc/fixture" &&
            printf '<!doctype html><title>Fixture Rustdoc</title>\n' > "$scratch/target/doc/fixture/index.html"
        exit $?
        ;;
