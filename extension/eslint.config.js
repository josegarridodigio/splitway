import js from '@eslint/js';

export default [
    {ignores: ['node_modules/']},
    js.configs.recommended,
    {
        languageOptions: {
            ecmaVersion: 2024,
            sourceType: 'module',
            globals: {
                // What GJS provides.
                console: 'readonly',
                print: 'readonly',
                printerr: 'readonly',
                ARGV: 'readonly',
                // What GNOME Shell provides.
                global: 'readonly',
            },
        },
        rules: {
            'array-bracket-spacing': 'error',
            'arrow-parens': ['error', 'as-needed'],
            'comma-dangle': ['error', 'always-multiline'],
            'eqeqeq': 'error',
            'indent': ['error', 4, {SwitchCase: 0, ignoredNodes: ['CallExpression[callee.object.name=GObject] > ClassExpression:last-child']}],
            'no-unused-vars': ['error', {argsIgnorePattern: '^_'}],
            'no-var': 'error',
            'object-curly-spacing': 'error',
            'prefer-const': 'error',
            'quotes': ['error', 'single', {avoidEscape: true}],
            'require-await': 'error',
            'semi': 'error',
        },
    },
];
