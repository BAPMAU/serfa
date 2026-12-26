# Runs the command of the `service` block of Formula/serfa.rb on a free port, with a
# temporary HOME and database, and checks that Serfa answers. It does not run
# `brew services`, nor launchd.
# Usage: ruby tools/formula/service.rb FORMULA BIN, where BIN is the folder of serfa.
require "open3"
require "pathname"
require "socket"
require "timeout"
require "tmpdir"

FORMULA, BIN = ARGV

# The part of Homebrew's service API that serfa.rb uses.
class Service
  attr_reader :command

  [:keep_alive, :log_path, :error_log_path].each { |name| define_method(name) { |_value| } }

  def opt_bin
    Pathname(BIN)
  end

  def var
    Pathname("/var")
  end

  def run(command)
    @command = command.map(&:to_s)
  end
end

class Formula
  class << self
    attr_reader :service_block

    [:desc, :homepage, :url, :sha256, :license, :head, :depends_on, :test].each do |name|
      define_method(name) { |*_args, &_block| }
    end

    def service(&block)
      @service_block = block
    end
  end
end

load File.expand_path(FORMULA)
service = Service.new
service.instance_eval(&Serfa.service_block)

Dir.mktmpdir do |home|
  port = TCPServer.open("127.0.0.1", 0) { |server| server.addr[1] }
  env = { "HOME" => home, "SERFA_ADDR" => nil }
  # The last value of an option wins: these replace any the block gives.
  disposable = ["--addr", "127.0.0.1:#{port}", "--data", "#{home}/serfa.db"]
  log = "#{home}/serfa.log"
  pid = spawn(env, *service.command, *disposable, [:out, :err] => log)
  begin
    # The CLI answers only once the server proved that it holds the token of this database.
    answered = false
    50.times do
      output, status = Open3.capture2e(env, "#{BIN}/serfa", "list", "--json", *disposable)
      break if (answered = status.success? && output.strip == "[]")

      sleep 0.2
    end
    raise "#{service.command.join(" ")} does not answer:\n#{File.read(log)}" unless answered

    puts "ok  #{service.command.join(" ")} answers"
  ensure
    Process.kill("TERM", pid)
    Timeout.timeout(10) { Process.wait(pid) }
  end
end
