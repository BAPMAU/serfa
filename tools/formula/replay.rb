# Runs the `install` and `test` blocks of Formula/serfa.rb without Homebrew, which
# would first upgrade the build tools of the machine.
# Usage: ruby tools/formula/replay.rb FORMULA SOURCE PREFIX [--skip-build]
# SOURCE is an extracted source tree, PREFIX an empty folder. Two sources need two
# CARGO_TARGET_DIR. With --skip-build, only the files are installed and `test`, which
# needs the program, does not run.
require "fileutils"
require "open3"
require "pathname"

FORMULA, SOURCE, PREFIX, SKIP_BUILD = ARGV

class Pathname
  def install(*sources)
    mkpath
    sources.flatten.each { |source| FileUtils.cp_r(source, self) }
  end
end

# The part of Homebrew's formula API that serfa.rb uses.
class Formula
  class << self
    attr_reader :stable_url, :test_block

    [:desc, :homepage, :sha256, :license, :head, :depends_on, :service].each do |name|
      define_method(name) { |*_args, &_block| }
    end

    def url(value)
      @stable_url = value
    end

    def test(&block)
      @test_block = block
    end
  end

  def head?
    false
  end

  def version
    self.class.stable_url[/serfa-([\d.]+)\.tar/, 1]
  end

  def bin
    Pathname(PREFIX)/"bin"
  end

  def pkgshare
    Pathname(PREFIX)/"share/serfa"
  end

  def std_cargo_args(path:)
    ["--locked", "--root=#{PREFIX}", "--path=#{path}"]
  end

  def system(*command)
    return if SKIP_BUILD

    Kernel.system(*command) || raise("failed: #{command.join(" ")}")
  end

  def shell_output(command)
    output, status = Open3.capture2(command)
    check(status.success?, command)
    output
  end

  def check(passed, what)
    raise "FAILED: #{what}" unless passed

    puts "ok  #{what}"
  end

  def assert_equal(expected, actual)
    check(expected == actual, "#{actual} is #{expected}")
  end

  def assert_path_exists(path)
    check(path.exist?, path.cleanpath)
  end

  def refute_empty(list)
    check(!list.empty?, "#{list.length} found")
  end
end

raise "SKIP_BUILD is --skip-build, not #{SKIP_BUILD}" unless [nil, "--skip-build"].include?(SKIP_BUILD)

load File.expand_path(FORMULA)
serfa = Serfa.new
Dir.chdir(SOURCE) { serfa.install }
serfa.instance_eval(&Serfa.test_block) unless SKIP_BUILD
