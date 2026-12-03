import { Field, FieldLabel } from "@/components/ui/field";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import type { Account } from "@/types/sftp";

interface AccountSelectProps {
    id: string;
    label: string;
    value: number;
    accounts: Account[];
    onChange: (id: number) => void;
}

// An id the account database doesn't name (a deleted user, a file unpacked from
// another machine) is still the current value, so it is offered as a bare number
// rather than leaving the trigger blank.
export function AccountSelect({ id, label, value, accounts, onChange }: AccountSelectProps) {
    const options = accounts.some((account) => account.id === value)
        ? accounts
        : [{ id: value, name: String(value) }, ...accounts];
    const items = options.map((account) => ({
        value: String(account.id),
        label: account.name === String(account.id) ? account.name : `${account.name} (${account.id})`,
    }));
    return (
        <Field className="min-w-0 flex-1">
            <FieldLabel htmlFor={id}>{label}</FieldLabel>
            <Select items={items} value={String(value)} onValueChange={(next) => onChange(Number(next))}>
                <SelectTrigger id={id} className="w-full">
                    <SelectValue />
                </SelectTrigger>
                <SelectContent>
                    {items.map((item) => (
                        <SelectItem key={item.value} value={item.value}>
                            {item.label}
                        </SelectItem>
                    ))}
                </SelectContent>
            </Select>
        </Field>
    );
}
