"""Makes the files of a release in the folder given: python tools/release.py FOLDER
Run from the project's folder. Nothing is uploaded."""
import os, pathlib, re, shutil, subprocess, sys

out = pathlib.Path(sys.argv[1]).resolve()
version = re.search(r'^version = "(.+)"', pathlib.Path("gui/Cargo.toml").read_text(encoding="utf8"), re.M)[1]
# Without this the program would hold the names of folders on the PC it was built on.
home = pathlib.Path(os.environ.get("CARGO_HOME") or pathlib.Path.home() / ".cargo")
target = pathlib.Path(os.environ.get("CARGO_TARGET_DIR") or "target").absolute()
flags = [f"--remap-path-prefix={home}=cargo", f"--remap-path-prefix={pathlib.Path.cwd()}=src", f"--remap-path-prefix={target}=target"]
env = dict(os.environ, CARGO_ENCODED_RUSTFLAGS="\x1f".join(flags))
# These become part of the program.
subprocess.run([sys.executable, "tools/licences.py"], check=True)
subprocess.run(["cargo", "build", "--release", "-p", "undelete-gui"], env=env, check=True)

program = target / "release" / "UnShiftDelete.exe"
contents = program.read_bytes().lower()
for private in {str(p) for p in (home, target, pathlib.Path.cwd(), pathlib.Path.home())}:
    for text in (private, private.replace("\\", "/")):
        if text.lower().encode() in contents or text.lower().encode("utf-16le") in contents:
            sys.exit(f"The program still holds {text}")

out.mkdir(parents=True, exist_ok=True)
portable, setup = (out / f"UnShiftDelete-{version}-{kind}.exe" for kind in ("portable", "setup"))
shutil.copyfile(program, portable)
# The installer, made by Inno Setup. ISCC says where its compiler is, if it is not on the path.
subprocess.run([os.environ.get("ISCC", "iscc"), "/Qp", f"/DVersion={version}", f"/DProgram={program}", f"/DOut={out}", "tools/setup.iss"], check=True)
for f in (portable, setup):
    print(f, f.stat().st_size)
