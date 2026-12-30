import type { LaunchAgentResponse, ProviderConfig } from '../types';

// Keep Windows separators and UNC prefixes intact. Quotes group one argument,
// doubled quotes inside a quoted section encode a literal quote. No shell expansion.
export function parseCliArgs(input: string): string[] {
  const args: string[] = [];
  let token = '';
  let started = false;
  let quote = '';
  for (let i = 0; i < input.length; i++) {
    const char = input[i];
    if (quote) {
      if (char !== quote) token += char;
      else if (input[i + 1] === quote) {
        token += quote;
        i++;
      } else quote = '';
    } else if (/\s/.test(char)) {
      if (started) args.push(token);
      token = '';
      started = false;
    } else {
      started = true;
      if (char === '"' || char === "'") quote = char;
      else token += char;
    }
  }
  if (quote) throw new Error('参数模板中的引号没有闭合，请补全后再试。');
  if (started) args.push(token);
  return args;
}

export function formatCliArgs(args: string[] = []): string {
  return args.map((arg) => !arg || /[\s"']/.test(arg)
    ? '"' + arg.replaceAll('"', '""') + '"'
    : arg
  ).join(' ');
}

export function usesCliModel(provider: ProviderConfig) {
  return provider.cli_args_template?.some((arg) => arg.includes('{{model}}')) ?? false;
}

export function agentActionFailed(result: LaunchAgentResponse) {
  if (result.execution_status === 'bundle_ready') return false;
  return !result.executed || !(result.execution_status === 'completed' ||
    result.execution_status.startsWith('desktop_launched'));
}
