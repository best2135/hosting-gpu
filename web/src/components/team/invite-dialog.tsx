import { Tag, UserPlus } from "lucide-react"
import { CopyCommand } from "@/components/copy-command"
import { ExternalLink, JoinSteps } from "@/components/team/join-steps"
import { Button } from "@/components/ui/button"
import { Callout } from "@/components/ui/callout"
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle, DialogTrigger } from "@/components/ui/dialog"
import { useDashboard } from "@/app/dashboard-context"
import { coordinatorHttpUrl } from "@/lib/coordinator-url"
import { TAILSCALE_LINKS } from "@/lib/team"

export function InviteDialog() {
  const { coordinator } = useDashboard()
  return (
    <Dialog>
      <DialogTrigger render={<Button variant="brand" />}>
        <UserPlus data-icon="inline-start" />
        Invite a friend
      </DialogTrigger>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>Invite a friend</DialogTitle>
          <DialogDescription>
            There are no passwords here. Everyone signs in with their own Tailscale account, so inviting someone means
            giving them a way onto the tailnet.
          </DialogDescription>
        </DialogHeader>
        <div className="flex flex-col gap-1.5">
          <p className="text-xs font-medium text-muted-foreground">Dashboard link</p>
          <CopyCommand text={coordinatorHttpUrl(coordinator)} variant="url" label="Copy dashboard link" />
        </div>
        <JoinSteps
          steps={[
            {
              title: "Give them access in Tailscale",
              body: (
                <>
                  If they'll only use GPUs, share the coordinator's machine with them from{" "}
                  <ExternalLink href={TAILSCALE_LINKS.machines}>Machines</ExternalLink>. If they'll also host a GPU, invite
                  them to your tailnet from <ExternalLink href={TAILSCALE_LINKS.users}>Users</ExternalLink> instead: a
                  shared machine can't be reached back, so their host's interactive sessions wouldn't open.
                </>
              ),
            },
            {
              title: "They install Tailscale",
              body: (
                <>
                  From <ExternalLink href={TAILSCALE_LINKS.download}>tailscale.com/download</ExternalLink>, signed in with their
                  own account.
                </>
              ),
            },
            {
              title: "They open the link",
              body: "Tailscale tells the dashboard who they are, and they show up on this page.",
            },
          ]}
        />
        <Callout tone="warning" icon={<Tag />} title="Don't tag their machines">
          A tagged device has no personal identity in Tailscale, so the coordinator refuses it.
        </Callout>
      </DialogContent>
    </Dialog>
  )
}
